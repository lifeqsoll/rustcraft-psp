pub(crate) const SNAPSHOT_HEADER: [u8; 16] = [
    b'R', b'C', b'P', b'S', b'F', b'B', b'0', b'2', // Top-down format marker.
    0xe0, 0x01, // 480 visible pixels.
    0x10, 0x01, // 272 visible rows.
    0x00, 0x02, // Source framebuffer stride: 512 pixels.
    0x01, 0x00, // Pixel format marker: PSP PSM5650 (BGR5650).
];

pub(crate) const SNAPSHOT_PATH: &str = "ms0:/PSP/SAVEDATA/RCPSF018/FRAMEBUFFER.RAW";
