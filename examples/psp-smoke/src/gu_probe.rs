#![no_std]
#![no_main]

use rustcraft_platform_api::{
    Camera, ErrorKind, Matrix4, MeshData, Operation, PlatformError, PlatformResult, RenderPass,
    RenderVertex, Renderer,
};
use rustcraft_platform_psp::PspRenderer;

psp::module!("psp_gu_probe", 1, 0);

type ProbeRenderer = PspRenderer<1, 3, 1, 64>;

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
        Ok(()) => psp::dprintln!("GU_RECOVERY_PASS"),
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
    Ok(())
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
