#![no_std]
#![no_main]

use rustcraft_platform_api::{
    Camera, ErrorKind, Matrix4, MeshData, OpenOptions, Operation, PlatformError, PlatformResult,
    RenderPass, RenderVertex, Renderer, SeekFrom, Storage, TextureData, TextureFormat,
    TextureRegionData, read_exact,
};
use rustcraft_platform_psp::{PspRenderer, PspStorage};

psp::module!("psp_gu_probe", 1, 0);

type ProbeRenderer = PspRenderer<3, 3, 2, 64>;

const CAPTURE_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RCGU0001";
const FRAME_PATTERN: [(u32, u16, &str); 4] = [
    (0xff00_00ff, 0x001f, "ms0:/PSP/SAVEDATA/RCGU0001/RED.RAW"),
    (0xff00_ff00, 0x07e0, "ms0:/PSP/SAVEDATA/RCGU0001/GREEN.RAW"),
    (0xffff_0000, 0xf800, "ms0:/PSP/SAVEDATA/RCGU0001/BLUE.RAW"),
    (
        0xffff_00ff,
        0xf81f,
        "ms0:/PSP/SAVEDATA/RCGU0001/MAGENTA.RAW",
    ),
];

const TRIANGLE: [RenderVertex; 3] = [
    RenderVertex::new([0.0, 0.0], 0xffff_ffff, [-0.5, -0.5, -2.0]),
    RenderVertex::new([0.0, 0.0], 0xffff_ffff, [0.5, -0.5, -2.0]),
    RenderVertex::new([0.0, 0.0], 0xffff_ffff, [0.0, 0.5, -2.0]),
];
const TEXTURED_FRAMES: usize = 32;
const DRAWS_PER_TEXTURE_FRAME: usize = 48;
const TEXTURED_CAPTURES: [&str; 4] = [
    "ms0:/PSP/SAVEDATA/RCGU0001/TEX28.RAW",
    "ms0:/PSP/SAVEDATA/RCGU0001/TEX29.RAW",
    "ms0:/PSP/SAVEDATA/RCGU0001/TEX30.RAW",
    "ms0:/PSP/SAVEDATA/RCGU0001/TEX31.RAW",
];

fn psp_main() {
    if let Err(error) = psp::callback::setup_exit_callback() {
        psp::dprintln!("Exit callback failed: {:?}", error);
        // SAFETY: this terminates the current diagnostic application.
        unsafe { psp::sys::sceKernelExitGame() };
        return;
    }

    match run() {
        Ok(()) => {
            psp::dprintln!("GU_RECOVERY_PASS");
            psp::dprintln!("GU_HANDLE_REUSE_PASS 65535 cycles per slot");
            psp::dprintln!("GU_SCANOUT_PASS 4 x 480x272");
            psp::dprintln!("GU_TEXTURE_PASS 32 frames, 48 draws/frame, 4 captured");
        }
        Err((stage, error)) => psp::dprintln!("GU_RECOVERY_FAIL {} {:?}", stage, error),
    }
    psp::dprintln!("Press HOME to exit.");
    loop {
        // SAFETY: this only delays the current thread until the next display refresh.
        unsafe { psp::sys::sceDisplayWaitVblankStart() };
    }
}

fn run() -> Result<(), (&'static str, PlatformError)> {
    let camera = Camera::new(
        60.0,
        480.0 / 272.0,
        0.1,
        32.0,
        [0.0; 3],
        [0.0, 0.0, -1.0],
        [0.0, 1.0, 0.0],
    )
    .map_err(|error| ("camera", error))?;
    // The direction and up vectors are valid, but the view translation overflows.
    let rejected_camera = Camera::new(
        60.0,
        480.0 / 272.0,
        0.1,
        32.0,
        [3.0e38, 3.0e38, 0.0],
        [2.0e38, 2.0e38, 0.0],
        [0.0, 0.0, 1.0e-25],
    )
    .map_err(|error| ("camera fixture", error))?;
    let invalid = PlatformError::new(Operation::Render, ErrorKind::InvalidValue, 0);

    if !matches!(
        PspRenderer::<1, 65_536, 1, 64>::new(),
        Err(error) if error == invalid
    ) {
        return Err(("primitive count", invalid));
    }

    let mut renderer = ProbeRenderer::new().map_err(|error| ("initialization", error))?;
    verify_slot_reuse(&mut renderer).map_err(|error| ("slot reuse", error))?;
    if renderer.begin_frame(&rejected_camera, 0) != Err(invalid) {
        return Err(("camera rejection", invalid));
    }
    draw(&mut renderer, &camera, true).map_err(|error| ("after camera rejection", error))?;
    draw(&mut renderer, &camera, false).map_err(|error| ("abandoned frame", error))?;
    drop(renderer);

    let mut replacement = ProbeRenderer::new().map_err(|error| ("restart", error))?;
    draw(&mut replacement, &camera, true).map_err(|error| ("after restart", error))?;
    verify_scanout(&mut replacement, &camera).map_err(|error| ("scanout", error))?;
    verify_textured_draws(&mut replacement, &camera).map_err(|error| ("texture", error))?;
    Ok(())
}

fn verify_slot_reuse(renderer: &mut ProbeRenderer) -> PlatformResult<()> {
    let mesh_data = MeshData::new(&TRIANGLE, None, RenderPass::Opaque)?;
    let texels = psp::Align16([0_u8; 64]);
    let texture_data = TextureData::new(4, 4, 4, TextureFormat::Rgba8888, &texels.0)?;
    let stale_mesh = renderer.upload_mesh(mesh_data)?;
    let stale_texture = renderer.upload_texture(texture_data)?;
    renderer.release_mesh(stale_mesh)?;
    renderer.release_texture(stale_texture)?;
    for _ in 1..u16::MAX {
        let mesh = renderer.upload_mesh(mesh_data)?;
        let texture = renderer.upload_texture(texture_data)?;
        renderer.release_mesh(mesh)?;
        renderer.release_texture(texture)?;
    }

    let mesh = renderer.upload_mesh(mesh_data)?;
    let texture = renderer.upload_texture(texture_data)?;
    let invalid = PlatformError::new(Operation::Render, ErrorKind::InvalidValue, 0);
    if mesh.index != stale_mesh.index
        || texture.index != stale_texture.index
        || renderer.release_mesh(stale_mesh) != Err(invalid)
        || renderer.release_texture(stale_texture) != Err(invalid)
    {
        return Err(invalid);
    }
    renderer.release_mesh(mesh)?;
    renderer.release_texture(texture)
}

fn verify_scanout(renderer: &mut ProbeRenderer, camera: &Camera) -> PlatformResult<()> {
    let mut storage = PspStorage;
    let directory = match storage.open_dir(CAPTURE_DIRECTORY) {
        Ok(directory) => directory,
        Err(_) => {
            storage.create_dir(CAPTURE_DIRECTORY)?;
            storage.open_dir(CAPTURE_DIRECTORY)?
        }
    };
    storage.close_dir(directory)?;
    let mut offsets = [0; FRAME_PATTERN.len()];
    for (index, (color, pixel, path)) in FRAME_PATTERN.into_iter().enumerate() {
        renderer.begin_frame(camera, color)?;
        renderer.submit_frame()?;
        let audit = renderer.capture_current_framebuffer_snapshot(path)?;
        let offset = audit.actual_display_offset;
        if offset != audit.expected_display_offset
            || offset == audit.draw_offset
            || (index > 0 && offset == offsets[index - 1])
            || (index > 1 && offset != offsets[index - 2])
        {
            return Err(PlatformError::new(
                Operation::Render,
                ErrorKind::InvalidValue,
                index as i32,
            ));
        }
        offsets[index] = offset;
        verify_pixels(&mut storage, path, |_, _, found| found == pixel)?;
    }
    Ok(())
}

fn verify_textured_draws(renderer: &mut ProbeRenderer, camera: &Camera) -> PlatformResult<()> {
    let mut storage = PspStorage;
    let format = TextureFormat::Rgba8888;
    let unchanged = psp::Align16(core::array::from_fn::<_, 64, _>(|index| {
        [255, 255, 0, 255][index % 4]
    }));
    let adjacent = psp::Align16(core::array::from_fn::<_, 64, _>(|index| {
        [255, 0, 255, 255][index % 4]
    }));
    let texture = renderer.upload_texture(TextureData::new(4, 4, 4, format, &unchanged.0)?)?;
    let adjacent_texture =
        renderer.upload_texture(TextureData::new(4, 4, 4, format, &adjacent.0)?)?;
    let modified_vertices =
        TRIANGLE.map(|vertex| RenderVertex::new([0.875, 0.875], 0xffff_ffff, vertex.position));
    let modified = renderer.upload_mesh(MeshData::new(
        &modified_vertices,
        Some(texture),
        RenderPass::Opaque,
    )?)?;
    let unmodified =
        renderer.upload_mesh(MeshData::new(&TRIANGLE, Some(texture), RenderPass::Opaque)?)?;
    let adjacent_mesh = renderer.upload_mesh(MeshData::new(
        &TRIANGLE,
        Some(adjacent_texture),
        RenderPass::Opaque,
    )?)?;
    let left = Matrix4::translation(-1.2, 0.0, 0.0)?;
    let center = Matrix4::identity();
    let right = Matrix4::translation(1.2, 0.0, 0.0)?;
    let colors = [
        ([255, 0, 0, 255], 0x001f),
        ([0, 255, 0, 255], 0x07e0),
        ([0, 0, 255, 255], 0xf800),
    ];
    for frame in 0..TEXTURED_FRAMES {
        let (rgba, foreground) = colors[frame % colors.len()];
        let mut texels = [0; 16];
        for texel in texels.chunks_exact_mut(4) {
            texel.copy_from_slice(&rgba);
        }
        renderer.update_texture_region(
            texture,
            TextureRegionData::new(2, 2, 2, 2, format, &texels)?,
        )?;
        renderer.begin_frame(camera, 0xff00_0000)?;
        for _ in 0..DRAWS_PER_TEXTURE_FRAME / 3 {
            renderer.draw_mesh(modified, &left)?;
            renderer.draw_mesh(adjacent_mesh, &right)?;
            renderer.draw_mesh(unmodified, &center)?;
        }
        renderer.submit_frame()?;

        if let Some(capture) = frame.checked_sub(TEXTURED_FRAMES - TEXTURED_CAPTURES.len()) {
            let path = TEXTURED_CAPTURES[capture];
            let audit = renderer.capture_current_framebuffer_snapshot(path)?;
            if audit.actual_display_offset != audit.expected_display_offset
                || audit.actual_display_offset == audit.draw_offset
            {
                return Err(PlatformError::new(
                    Operation::Render,
                    ErrorKind::InvalidValue,
                    frame as i32,
                ));
            }
            verify_pixels(&mut storage, path, |x, y, found| {
                // Compare interior and exterior pixels without depending on
                // the rasterizer's rounding rules at triangle edges.
                for (center, expected) in [(99, foreground), (240, 0x07ff), (381, 0xf81f)] {
                    if (center - 8..center + 8).contains(&x) && (132..147).contains(&y) {
                        return found == expected;
                    }
                    if (center - 64..center + 64).contains(&x) && (72..200).contains(&y) {
                        return found == 0 || found == expected;
                    }
                }
                found == 0
            })?;
        }
    }
    renderer.release_mesh(modified)?;
    renderer.release_mesh(unmodified)?;
    renderer.release_mesh(adjacent_mesh)?;
    renderer.release_texture(texture)?;
    renderer.release_texture(adjacent_texture)
}

fn verify_pixels(
    storage: &mut PspStorage,
    path: &str,
    accepts: impl Fn(usize, usize, u16) -> bool,
) -> PlatformResult<()> {
    let file = storage.open(path, OpenOptions::READ)?;
    let invalid = PlatformError::new(Operation::Read, ErrorKind::InvalidValue, 0);
    let result = (|| {
        let mut header = [0; 16];
        read_exact(storage, file, &mut header)?;
        if header != *b"RCPSFB02\xe0\x01\x10\x01\x00\x02\x01\x00" {
            return Err(invalid);
        }
        let mut row = [0; 480 * 2];
        for y in 0..272 {
            read_exact(storage, file, &mut row)?;
            if row
                .chunks_exact(2)
                .enumerate()
                .any(|(x, color)| !accepts(x, y, u16::from_le_bytes([color[0], color[1]])))
            {
                return Err(PlatformError::new(
                    Operation::Read,
                    ErrorKind::InvalidValue,
                    (y + 1) as i32,
                ));
            }
        }
        let end = storage.seek(file, 0, SeekFrom::End)?;
        if end != (header.len() + row.len() * 272) as u64 {
            return Err(invalid);
        }
        Ok(())
    })();
    result.and(storage.close(file))
}

fn draw(renderer: &mut ProbeRenderer, camera: &Camera, submit: bool) -> PlatformResult<()> {
    let mesh = renderer.upload_mesh(MeshData::new(&TRIANGLE, None, RenderPass::Opaque)?)?;
    renderer.begin_frame(camera, 0xff40_3020)?;
    renderer.draw_mesh(mesh, &Matrix4::identity())?;
    if submit {
        renderer.submit_frame()?;
        renderer.release_mesh(mesh)?;
    }
    Ok(())
}
