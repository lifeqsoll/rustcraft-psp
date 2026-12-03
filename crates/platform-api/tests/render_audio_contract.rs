use core::mem::{align_of, offset_of, size_of};
use rustcraft_platform_api::{
    AudioChannels, Camera, FrameMetrics, FramebufferLayout, Matrix4, MeshData, Pcm16Block,
    RenderPass, RenderVertex, TextureData, TextureFormat,
};

#[test]
fn psp_framebuffer_layout_matches_spec_and_fits_standard_vram() {
    let layout = FramebufferLayout::new(480, 272, 512, 2, 2, 16, 2 * 1024 * 1024).unwrap();

    assert_eq!(layout.front_color_offset(), 0);
    assert_eq!(layout.back_color_offset(), 278_528);
    assert_eq!(layout.depth_offset(), 557_056);
    assert_eq!(layout.total_bytes(), 835_584);
    assert_eq!(layout.remaining_bytes(), 1_261_568);
    assert_eq!(layout.width(), 480);
    assert_eq!(layout.height(), 272);
    assert_eq!(layout.stride_pixels(), 512);
}

#[test]
fn framebuffer_layout_rejects_invalid_dimensions_alignment_and_capacity() {
    assert!(FramebufferLayout::new(0, 272, 512, 2, 2, 16, 2 * 1024 * 1024).is_err());
    assert!(FramebufferLayout::new(480, 272, 479, 2, 2, 16, 2 * 1024 * 1024).is_err());
    assert!(FramebufferLayout::new(480, 272, 512, 2, 2, 0, 2 * 1024 * 1024).is_err());
    assert!(FramebufferLayout::new(480, 272, 512, 2, 2, 24, 2 * 1024 * 1024).is_err());
    assert!(FramebufferLayout::new(480, 272, 512, 2, 2, 16, 835_583).is_err());
}

#[test]
fn framebuffer_layout_checks_arithmetic_overflow() {
    assert!(
        FramebufferLayout::new(u16::MAX, u16::MAX, u16::MAX, u8::MAX, u8::MAX, 16, u32::MAX)
            .is_err()
    );
}

#[test]
fn render_vertex_has_a_stable_aligned_gu_abi() {
    assert_eq!(size_of::<RenderVertex>(), 24);
    assert_eq!(align_of::<RenderVertex>(), 4);
    assert_eq!(offset_of!(RenderVertex, uv), 0);
    assert_eq!(offset_of!(RenderVertex, color), 8);
    assert_eq!(offset_of!(RenderVertex, position), 12);
    assert_eq!(
        RenderVertex::new([0.25, 0.75], 0xffff_ffff, [1.0, 2.0, 3.0]).uv,
        [0.25, 0.75]
    );
}

#[test]
fn texture_data_requires_pot_dimensions_complete_storage_and_16_byte_alignment() {
    #[repr(align(16))]
    struct AlignedPixels([u8; 16 * 16 * 4 + 16]);

    let pixels = AlignedPixels([0x5a; 16 * 16 * 4 + 16]);
    let texture = TextureData::new(
        16,
        16,
        16,
        TextureFormat::Rgba8888,
        &pixels.0[..16 * 16 * 4],
    )
    .unwrap();
    assert_eq!(texture.byte_len(), 1024);
    assert_eq!(texture.width(), 16);
    assert_eq!(texture.height(), 16);

    assert!(TextureData::new(12, 16, 16, TextureFormat::Rgba8888, &pixels.0).is_err());
    assert!(TextureData::new(16, 16, 8, TextureFormat::Rgba8888, &pixels.0).is_err());
    assert!(TextureData::new(16, 16, 16, TextureFormat::Rgba8888, &pixels.0[..1023]).is_err());
    assert!(TextureData::new(16, 16, 16, TextureFormat::Rgba8888, &pixels.0[1..1025]).is_err());
}

#[test]
fn mesh_and_camera_contracts_reject_invalid_inputs() {
    let vertices = [RenderVertex::default(); 3];
    assert!(MeshData::new(&vertices, None, RenderPass::Opaque).is_ok());
    assert!(MeshData::new(&vertices[..2], None, RenderPass::Opaque).is_err());

    let camera = Camera::new(
        70.0,
        480.0 / 272.0,
        0.1,
        100.0,
        [0.0, 0.0, 0.0],
        [0.0, 0.0, -1.0],
        [0.0, 1.0, 0.0],
    )
    .unwrap();
    assert_eq!(camera.aspect(), 480.0 / 272.0);
    assert!(
        Camera::new(
            0.0,
            1.0,
            0.1,
            100.0,
            [0.0; 3],
            [0.0, 0.0, -1.0],
            [0.0, 1.0, 0.0]
        )
        .is_err()
    );
    assert_eq!(size_of::<Matrix4>(), 64);
    assert_eq!(align_of::<Matrix4>(), 4);
}

#[test]
fn frame_metrics_aggregate_elapsed_time_without_wrapping() {
    let mut metrics = FrameMetrics::default();
    metrics.record_frame(16_667).unwrap();
    metrics.record_frame(33_333).unwrap();
    metrics.record_frame(40_000).unwrap();
    assert_eq!(metrics.frame_count(), 3);
    assert_eq!(metrics.total_frame_micros(), 90_000);
    assert_eq!(metrics.worst_frame_micros(), 40_000);
    assert_eq!(metrics.average_frame_micros(), Some(30_000));
    assert_eq!(FrameMetrics::default().average_frame_micros(), None);

    let mut edge = FrameMetrics::default();
    edge.record_frame(u64::MAX).unwrap();
    let before = edge;
    assert!(edge.record_frame(1).is_err());
    assert_eq!(edge, before);
}

#[test]
fn pcm_blocks_validate_rate_channels_and_bounded_frame_count() {
    let stereo = [0_i16; 512];
    let block = Pcm16Block::new(44_100, AudioChannels::Stereo, &stereo).unwrap();
    assert_eq!(block.frame_count(), 256);
    assert_eq!(block.sample_count(), 512);

    let mono = [0_i16; 128];
    assert_eq!(
        Pcm16Block::new(44_100, AudioChannels::Mono, &mono)
            .unwrap()
            .frame_count(),
        128
    );
    assert!(Pcm16Block::new(0, AudioChannels::Stereo, &stereo).is_err());
    assert!(Pcm16Block::new(44_100, AudioChannels::Stereo, &[0_i16; 3]).is_err());
    assert!(Pcm16Block::new(44_100, AudioChannels::Stereo, &[]).is_err());
    assert!(Pcm16Block::new(44_100, AudioChannels::Mono, &[0_i16; 2049]).is_err());
}
