#![no_std]
#![no_main]

use rustcraft_platform_api::{
    Camera, ErrorKind, Matrix4, MeshData, OpenOptions, Operation, PlatformError, PlatformResult,
    RenderPass, RenderVertex, Renderer, SeekFrom, Storage, read_exact,
};
use rustcraft_platform_psp::{PspRenderer, PspStorage};

psp::module!("psp_gu_probe", 1, 0);

type ProbeRenderer = PspRenderer<1, 3, 1, 64>;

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
            psp::dprintln!("GU_SCANOUT_PASS 4 x 480x272");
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
    if renderer.begin_frame(&rejected_camera, 0) != Err(invalid) {
        return Err(("camera rejection", invalid));
    }
    draw(&mut renderer, &camera, true).map_err(|error| ("after camera rejection", error))?;
    draw(&mut renderer, &camera, false).map_err(|error| ("abandoned frame", error))?;
    drop(renderer);

    let mut replacement = ProbeRenderer::new().map_err(|error| ("restart", error))?;
    draw(&mut replacement, &camera, true).map_err(|error| ("after restart", error))?;
    verify_scanout(&mut replacement, &camera).map_err(|error| ("scanout", error))?;
    Ok(())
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
        verify_pixels(&mut storage, path, pixel)?;
    }
    Ok(())
}

fn verify_pixels(storage: &mut PspStorage, path: &str, pixel: u16) -> PlatformResult<()> {
    let file = storage.open(path, OpenOptions::READ)?;
    let invalid = PlatformError::new(Operation::Read, ErrorKind::InvalidValue, 0);
    let result = (|| {
        let mut header = [0; 16];
        read_exact(storage, file, &mut header)?;
        if header != *b"RCPSFB02\xe0\x01\x10\x01\x00\x02\x01\x00" {
            return Err(invalid);
        }
        let pixel = pixel.to_le_bytes();
        let mut row = [0; 480 * 2];
        for y in 0..272 {
            read_exact(storage, file, &mut row)?;
            if row.chunks_exact(2).any(|color| color != pixel) {
                return Err(PlatformError::new(
                    Operation::Read,
                    ErrorKind::InvalidValue,
                    y + 1,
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
