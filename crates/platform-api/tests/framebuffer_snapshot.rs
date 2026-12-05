use rustcraft_platform_api::{Rgb565EncodeError, encode_rgb565_scanline};

#[test]
fn rgb565_scanline_is_little_endian_and_tightly_packed() {
    let pixels = [0xf800, 0x07e0, 0x001f];
    let mut encoded = [0; 6];
    encode_rgb565_scanline(&pixels, &mut encoded).unwrap();
    assert_eq!(encoded, [0x00, 0xf8, 0xe0, 0x07, 0x1f, 0x00]);
}

#[test]
fn rgb565_scanline_rejects_a_destination_with_the_wrong_size() {
    let mut encoded = [0; 1];
    assert_eq!(
        encode_rgb565_scanline(&[0x1234], &mut encoded),
        Err(Rgb565EncodeError::OutputLengthMismatch)
    );
}

#[test]
fn rgb565_scanline_accepts_an_empty_row() {
    assert_eq!(encode_rgb565_scanline(&[], &mut []), Ok(()));
}
