use rustcraft_platform_api::{
    U16ScanlineEncodeError, encode_u16_scanline_le, framebuffer_row_offset_top_down,
};

#[test]
fn framebuffer_snapshot_keeps_display_rows_top_down() {
    assert_eq!(framebuffer_row_offset_top_down(0, 512, 272), Some(0));
    assert_eq!(framebuffer_row_offset_top_down(1, 512, 272), Some(512));
    assert_eq!(
        framebuffer_row_offset_top_down(271, 512, 272),
        Some(138_752)
    );
    assert_eq!(framebuffer_row_offset_top_down(272, 512, 272), None);
}

#[test]
fn packed_u16_scanline_is_little_endian_and_tightly_packed() {
    let pixels = [0xf800, 0x07e0, 0x001f];
    let mut encoded = [0; 6];
    encode_u16_scanline_le(&pixels, &mut encoded).unwrap();
    assert_eq!(encoded, [0x00, 0xf8, 0xe0, 0x07, 0x1f, 0x00]);
}

#[test]
fn packed_u16_scanline_rejects_a_destination_with_the_wrong_size() {
    let mut encoded = [0; 1];
    assert_eq!(
        encode_u16_scanline_le(&[0x1234], &mut encoded),
        Err(U16ScanlineEncodeError::OutputLengthMismatch)
    );
}

#[test]
fn packed_u16_scanline_accepts_an_empty_row() {
    assert_eq!(encode_u16_scanline_le(&[], &mut []), Ok(()));
}

#[test]
fn top_down_framebuffer_row_offset_rejects_overflow() {
    assert_eq!(framebuffer_row_offset_top_down(2, usize::MAX, 3), None);
}
