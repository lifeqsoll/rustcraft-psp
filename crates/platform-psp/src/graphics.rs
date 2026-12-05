//! PSP GU/GUM rendering and bounded PCM output.

use alloc::vec::Vec;
use core::{ffi::c_void, mem::size_of, ptr};

use psp::{
    Align16,
    audio::{AudioChannel, AudioFormat},
    cache::dcache_writeback_range,
    sys::{
        self, AlphaFunc, BlendFactor, BlendOp, ClearBuffer, DepthFunc, DisplayPixelFormat,
        DisplaySetBufSync, FrontFaceDirection, GuContextType, GuPrimitive, GuState, GuSyncBehavior,
        GuSyncMode, MatrixMode, MipmapLevel, ScePspFMatrix4, ScePspFVector4, ShadingModel,
        TextureColorComponent, TextureEffect, TextureFilter, TexturePixelFormat, VertexType,
    },
};
use rustcraft_platform_api::{
    Audio, Camera, Clock, ErrorKind, FrameMetrics, FramebufferLayout, Matrix4, MeshData,
    MeshHandle, Operation, Pcm16Block, PlatformError, PlatformResult, RenderPass, RenderVertex,
    Renderer, TextureBindingCache, TextureData, TextureFormat, TextureHandle,
};
#[cfg(feature = "framebuffer-snapshot")]
use rustcraft_platform_api::{
    OpenOptions, Storage, encode_u16_scanline_le, framebuffer_row_offset_top_down, write_all,
};

const SCREEN_WIDTH: u16 = 480;
const SCREEN_HEIGHT: u16 = 272;
const FRAME_STRIDE: u16 = 512;
const SURFACE_ALIGNMENT: u32 = 16;
const COMMAND_LIST_WORDS: usize = 4096;
const AUDIO_FRAMES: usize = 256;
const AUDIO_RATE: u32 = 44_100;
const FOG_START_FAR_FRACTION: f32 = 0.65;

fn error(operation: Operation, kind: ErrorKind, code: i32) -> PlatformError {
    PlatformError::new(operation, kind, code)
}

struct MeshSlot {
    vertices: Vec<RenderVertex>,
    vertex_count: usize,
    texture: Option<TextureHandle>,
    pass: Option<RenderPass>,
    generation: u16,
}

impl MeshSlot {
    fn new() -> Self {
        Self {
            vertices: Vec::new(),
            vertex_count: 0,
            texture: None,
            pass: None,
            generation: 1,
        }
    }

    fn store_vertices(&mut self, vertices: &[RenderVertex]) -> PlatformResult<()> {
        self.vertices.clear();
        self.vertices
            .try_reserve_exact(vertices.len())
            .map_err(|_| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        self.vertices.extend_from_slice(vertices);
        self.vertex_count = vertices.len();
        Ok(())
    }
}

struct TextureSlot {
    byte_len: usize,
    width: u16,
    height: u16,
    stride_pixels: u16,
    vram_offset: u32,
    format: Option<TextureFormat>,
    generation: u16,
}

impl TextureSlot {
    fn new(vram_offset: u32) -> Self {
        Self {
            byte_len: 0,
            width: 0,
            height: 0,
            stride_pixels: 0,
            vram_offset,
            format: None,
            generation: 1,
        }
    }
}

/// Bounded PSP renderer. Capacities are supplied by the caller; vertex buffers
/// grow in managed memory only as meshes are uploaded.
pub struct PspRenderer<
    const MESHES: usize,
    const VERTICES_PER_MESH: usize,
    const TEXTURES: usize,
    const TEXTURE_BYTES: usize,
> {
    command_list: Align16<[u32; COMMAND_LIST_WORDS]>,
    meshes: Vec<MeshSlot>,
    textures: Vec<TextureSlot>,
    texture_vram_base: *mut u8,
    texture_arena_bytes: u32,
    framebuffer: FramebufferLayout,
    draw_offset: u32,
    display_offset: u32,
    clock: crate::PspMonotonicClock,
    frame_started: Option<u64>,
    metrics: FrameMetrics,
    last_pass: Option<RenderPass>,
    texture_binding_cache: TextureBindingCache,
    #[cfg(feature = "render-stats")]
    frame_pass_draw_counts: [u32; 3],
    #[cfg(feature = "render-stats")]
    last_command_list_bytes: i32,
    #[cfg(feature = "framebuffer-snapshot")]
    framebuffer_snapshot_requested: bool,
}

impl<
    const MESHES: usize,
    const VERTICES_PER_MESH: usize,
    const TEXTURES: usize,
    const TEXTURE_BYTES: usize,
> PspRenderer<MESHES, VERTICES_PER_MESH, TEXTURES, TEXTURE_BYTES>
{
    pub fn new() -> PlatformResult<Self> {
        if MESHES == 0
            || MESHES > usize::from(u16::MAX)
            || VERTICES_PER_MESH == 0
            || TEXTURES > usize::from(u16::MAX)
            || TEXTURE_BYTES == 0
        {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }

        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(MESHES)
            .map_err(|_| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        for _ in 0..MESHES {
            meshes.push(MeshSlot::new());
        }

        // SAFETY: sceGeEdramGetSize is a zero-argument system query.
        let vram_capacity = unsafe { sys::sceGeEdramGetSize() };
        let framebuffer = FramebufferLayout::new(
            SCREEN_WIDTH,
            SCREEN_HEIGHT,
            FRAME_STRIDE,
            2,
            2,
            SURFACE_ALIGNMENT,
            vram_capacity,
        )?;
        if framebuffer.front_color_offset() % SURFACE_ALIGNMENT != 0
            || framebuffer.back_color_offset() % SURFACE_ALIGNMENT != 0
            || framebuffer.depth_offset() % SURFACE_ALIGNMENT != 0
        {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }

        let texture_arena = framebuffer.reserve_texture_slots(
            u32::try_from(TEXTURE_BYTES)
                .map_err(|_| error(Operation::Render, ErrorKind::Overflow, 0))?,
            u16::try_from(TEXTURES)
                .map_err(|_| error(Operation::Render, ErrorKind::Overflow, 0))?,
            SURFACE_ALIGNMENT,
        )?;
        // SAFETY: sceGeEdramGetAddr returns the base of the eDRAM region whose
        // capacity was used to validate the framebuffer and texture arena.
        let texture_vram_base = unsafe { sys::sceGeEdramGetAddr().cast::<u8>() };
        if texture_vram_base.is_null() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let texture_arena_bytes = texture_arena.reserved_bytes();

        let mut textures = Vec::new();
        textures
            .try_reserve_exact(TEXTURES)
            .map_err(|_| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        for index in 0..TEXTURES {
            let texture_index = index as u16;
            let vram_offset = texture_arena
                .slot_offset(texture_index)
                .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
            textures.push(TextureSlot::new(vram_offset));
        }

        let mut renderer = Self {
            command_list: Align16([0; COMMAND_LIST_WORDS]),
            meshes,
            textures,
            texture_vram_base,
            texture_arena_bytes,
            framebuffer,
            draw_offset: framebuffer.front_color_offset(),
            display_offset: framebuffer.back_color_offset(),
            clock: crate::PspMonotonicClock::new(crate::PspClock),
            frame_started: None,
            metrics: FrameMetrics::default(),
            last_pass: None,
            texture_binding_cache: TextureBindingCache::new(),
            #[cfg(feature = "render-stats")]
            frame_pass_draw_counts: [0; 3],
            #[cfg(feature = "render-stats")]
            last_command_list_bytes: 0,
            #[cfg(feature = "framebuffer-snapshot")]
            framebuffer_snapshot_requested: false,
        };
        renderer.initialize_gu();
        Ok(renderer)
    }

    /// Accounts for renderer metadata and currently reserved heap-backed mesh vertices.
    pub fn memory_bytes(&self) -> usize {
        let metadata_bytes = self.meshes.capacity().saturating_mul(size_of::<MeshSlot>());
        let texture_metadata_bytes = self
            .textures
            .capacity()
            .saturating_mul(size_of::<TextureSlot>());
        self.meshes.iter().fold(
            size_of::<Self>()
                .saturating_add(metadata_bytes)
                .saturating_add(texture_metadata_bytes),
            |total, mesh| {
                total.saturating_add(
                    mesh.vertices
                        .capacity()
                        .saturating_mul(size_of::<RenderVertex>()),
                )
            },
        )
    }

    /// Starts a new pass-order group for screen-space overlays after world meshes.
    /// The next draw reapplies its GU state even if the world ended translucent.
    pub fn begin_overlay_passes(&mut self) -> PlatformResult<()> {
        if self.frame_started.is_none() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        self.last_pass = None;
        Ok(())
    }

    #[cfg(feature = "render-stats")]
    pub fn render_debug_stats(&self) -> (i32, usize, [u32; 3]) {
        (
            self.last_command_list_bytes,
            size_of::<[u32; COMMAND_LIST_WORDS]>(),
            self.frame_pass_draw_counts,
        )
    }

    pub const fn framebuffer_layout(&self) -> FramebufferLayout {
        self.framebuffer
    }

    /// Number of eDRAM bytes reserved for texture slots.
    pub const fn texture_vram_reserved_bytes(&self) -> u32 {
        self.texture_arena_bytes
    }

    pub fn edram_used_bytes(&self) -> u32 {
        self.framebuffer
            .total_bytes()
            .saturating_add(self.texture_arena_bytes)
    }

    pub fn edram_free_bytes(&self) -> u32 {
        self.framebuffer
            .remaining_bytes()
            .saturating_sub(self.texture_arena_bytes)
    }

    /// Saves the next submitted world frame to the Memory Stick for display-path diagnosis.
    #[cfg(feature = "framebuffer-snapshot")]
    pub fn request_framebuffer_snapshot(&mut self) {
        self.framebuffer_snapshot_requested = true;
    }

    #[cfg(feature = "framebuffer-snapshot")]
    fn save_framebuffer_snapshot(&self) -> PlatformResult<()> {
        use crate::framebuffer_snapshot::{SNAPSHOT_HEADER, SNAPSHOT_PATH};

        let mut display_buffer = ptr::null_mut::<c_void>();
        let mut buffer_width = 0_usize;
        let mut pixel_format = DisplayPixelFormat::Psm5650;
        // submit_frame queues the completed surface for the next VBlank; wait
        // for that latch before asking the display API which buffer is active.
        unsafe { sys::sceDisplayWaitVblankStart() };
        // SAFETY: The output pointers are valid locals; Immediate reads the
        // display surface latched after the just-completed submit.
        let result = unsafe {
            sys::sceDisplayGetFrameBuf(
                &mut display_buffer,
                &mut buffer_width,
                &mut pixel_format,
                DisplaySetBufSync::Immediate,
            )
        };
        if result < 0
            || display_buffer.is_null()
            || buffer_width != usize::from(FRAME_STRIDE)
            || !matches!(pixel_format, DisplayPixelFormat::Psm5650)
        {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, result));
        }

        let mut storage = crate::PspStorage;
        let file = storage.open(
            SNAPSHOT_PATH,
            OpenOptions {
                read: false,
                write: true,
                create: true,
                truncate: true,
                append: false,
            },
        )?;
        let write_result = (|| {
            write_all(&mut storage, file, &SNAPSHOT_HEADER)?;
            let mut row_bytes = [0_u8; SCREEN_WIDTH as usize * 2];
            // SAFETY: The completed GU frame is in the checked eDRAM color
            // surface. sceGeEdramGetAddr returns the cached 0x04000000 alias;
            // use the PSP's cache-through alias for CPU readback so stale
            // cache lines cannot hide the GE's writes. The display pointer
            // comes from sceDisplayGetFrameBuf and its row stride was checked.
            unsafe {
                let cache_through = (display_buffer as u32 | 0x4000_0000) as *const u16;
                for y in 0..usize::from(SCREEN_HEIGHT) {
                    // The display buffer is row-major from its top row. Keep
                    // the capture in the same order as the on-screen image.
                    let source_row = framebuffer_row_offset_top_down(
                        y,
                        buffer_width,
                        usize::from(SCREEN_HEIGHT),
                    )
                    .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
                    let row = core::slice::from_raw_parts(
                        cache_through.add(source_row),
                        usize::from(SCREEN_WIDTH),
                    );
                    encode_u16_scanline_le(row, &mut row_bytes).map_err(|_| {
                        error(Operation::Render, ErrorKind::InvalidValue, 0)
                    })?;
                    write_all(&mut storage, file, &row_bytes)?;
                }
            }
            storage.flush(file)
        })();
        let close_result = storage.close(file);
        write_result?;
        close_result?;
        psp::dprintln!(
            "RUSTCRAFT_FRAMEBUFFER_SNAPSHOT path={} width={} height={} stride={} format=psm5650",
            SNAPSHOT_PATH,
            SCREEN_WIDTH,
            SCREEN_HEIGHT,
            FRAME_STRIDE
        );
        Ok(())
    }

    fn initialize_gu(&mut self) {
        // SAFETY: This renderer is the sole GU/eDRAM owner in the diagnostic.
        // All framebuffer offsets were checked against sceGeEdramGetSize.
        unsafe {
            sys::sceGuInit();
            sys::sceGuStart(
                GuContextType::Direct,
                ptr::addr_of_mut!(self.command_list.0).cast::<c_void>(),
            );
            sys::sceGuDrawBuffer(
                DisplayPixelFormat::Psm5650,
                self.framebuffer.front_color_offset() as *mut c_void,
                i32::from(FRAME_STRIDE),
            );
            sys::sceGuDispBuffer(
                i32::from(SCREEN_WIDTH),
                i32::from(SCREEN_HEIGHT),
                self.framebuffer.back_color_offset() as *mut c_void,
                i32::from(FRAME_STRIDE),
            );
            sys::sceGuDepthBuffer(
                self.framebuffer.depth_offset() as *mut c_void,
                i32::from(FRAME_STRIDE),
            );
            sys::sceGuOffset(
                2048 - (u32::from(SCREEN_WIDTH) / 2),
                2048 - (u32::from(SCREEN_HEIGHT) / 2),
            );
            sys::sceGuViewport(
                2048,
                2048,
                i32::from(SCREEN_WIDTH),
                i32::from(SCREEN_HEIGHT),
            );
            sys::sceGuDepthRange(65_535, 0);
            sys::sceGuScissor(0, 0, i32::from(SCREEN_WIDTH), i32::from(SCREEN_HEIGHT));
            sys::sceGuEnable(GuState::ScissorTest);
            sys::sceGuDepthFunc(DepthFunc::GreaterOrEqual);
            sys::sceGuEnable(GuState::DepthTest);
            sys::sceGuEnable(GuState::CullFace);
            // Chunk and selection meshes use standard outward-facing triangle
            // winding. Keep the GU's front-face rule aligned with that contract
            // so the camera sees the outside of blocks instead of their backs.
            sys::sceGuFrontFace(FrontFaceDirection::CounterClockwise);
            sys::sceGuShadeModel(ShadingModel::Smooth);
            sys::sceGuDisable(GuState::Texture2D);
            sys::sceGuFinish();
            sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            sys::sceDisplayWaitVblankStart();
            sys::sceGuDisplay(true);
        }
    }

    fn mesh_slot(&self, handle: MeshHandle) -> PlatformResult<&MeshSlot> {
        self.meshes
            .get(usize::from(handle.index))
            .filter(|slot| slot.pass.is_some() && slot.generation == handle.generation)
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))
    }

    fn texture_slot(&self, handle: TextureHandle) -> PlatformResult<&TextureSlot> {
        self.textures
            .get(usize::from(handle.index))
            .filter(|slot| slot.format.is_some() && slot.generation == handle.generation)
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))
    }
}

impl<
    const MESHES: usize,
    const VERTICES_PER_MESH: usize,
    const TEXTURES: usize,
    const TEXTURE_BYTES: usize,
> Renderer for PspRenderer<MESHES, VERTICES_PER_MESH, TEXTURES, TEXTURE_BYTES>
{
    fn upload_texture(&mut self, texture: TextureData<'_>) -> PlatformResult<TextureHandle> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        if texture.byte_len() > TEXTURE_BYTES {
            return Err(error(Operation::Render, ErrorKind::BudgetExceeded, 0));
        }
        let texture_vram_base = self.texture_vram_base;
        let (index, slot) = self
            .textures
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.format.is_none())
            .ok_or_else(|| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        // The GE is fenced before this method is reachable. Copy the source
        // bytes directly into the reserved eDRAM slot so sampled texels do not
        // compete with main-RAM mesh vertices on the PSP memory bus.
        unsafe {
            ptr::copy(
                texture.pixels().as_ptr(),
                texture_vram_base.add(slot.vram_offset as usize),
                texture.byte_len(),
            );
        }
        slot.byte_len = texture.byte_len();
        slot.width = texture.width();
        slot.height = texture.height();
        slot.stride_pixels = texture.stride_pixels();
        slot.format = Some(texture.format());
        Ok(TextureHandle {
            index: index as u16,
            generation: slot.generation,
        })
    }

    fn release_texture(&mut self, texture: TextureHandle) -> PlatformResult<()> {
        if self.frame_started.is_some()
            || self
                .meshes
                .iter()
                .any(|mesh| mesh.pass.is_some() && mesh.texture == Some(texture))
        {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let slot = self
            .textures
            .get_mut(usize::from(texture.index))
            .filter(|slot| slot.format.is_some() && slot.generation == texture.generation)
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        slot.format = None;
        slot.byte_len = 0;
        slot.generation = next_generation(slot.generation);
        Ok(())
    }

    fn upload_mesh(&mut self, mesh: MeshData<'_>) -> PlatformResult<MeshHandle> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        if mesh.vertices().len() > VERTICES_PER_MESH {
            return Err(error(Operation::Render, ErrorKind::BudgetExceeded, 0));
        }
        if let Some(texture) = mesh.texture() {
            self.texture_slot(texture)?;
        }
        let (index, slot) = self
            .meshes
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.pass.is_none())
            .ok_or_else(|| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        slot.store_vertices(mesh.vertices())?;
        slot.texture = mesh.texture();
        slot.pass = Some(mesh.pass());
        let flush_bytes = slot
            .vertex_count
            .checked_mul(size_of::<RenderVertex>())
            .and_then(|len| u32::try_from(len).ok())
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        // SAFETY: The slot is four-byte aligned and the copied vertex slice is
        // exactly flush_bytes long. The GE reads it only after this writeback.
        unsafe {
            dcache_writeback_range(slot.vertices.as_ptr().cast(), flush_bytes);
        }
        Ok(MeshHandle {
            index: index as u16,
            generation: slot.generation,
        })
    }

    fn release_mesh(&mut self, mesh: MeshHandle) -> PlatformResult<()> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let slot = self
            .meshes
            .get_mut(usize::from(mesh.index))
            .filter(|slot| slot.pass.is_some() && slot.generation == mesh.generation)
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        slot.vertex_count = 0;
        slot.texture = None;
        slot.pass = None;
        slot.generation = next_generation(slot.generation);
        Ok(())
    }

    fn begin_frame(&mut self, camera: &Camera, clear_color: u32) -> PlatformResult<()> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let started = self.clock.now_micros()?;
        // SAFETY: The list is 16-byte aligned and was synchronized before its
        // previous reuse. rust-psp maps its GU command list to the uncached
        // KSEG1 alias; uploaded mesh/texture data uses explicit writeback.
        unsafe {
            sys::sceGuStart(
                GuContextType::Direct,
                ptr::addr_of_mut!(self.command_list.0).cast::<c_void>(),
            );
            sys::sceGuDrawBuffer(
                DisplayPixelFormat::Psm5650,
                self.draw_offset as *mut c_void,
                i32::from(FRAME_STRIDE),
            );
            // GU state persists between direct lists. A translucent pass masks
            // depth writes, so restore them before clearing the next frame's
            // depth buffer; setting this after sceGuClear leaves stale depth.
            sys::sceGuDepthMask(0);
            sys::sceGuClearColor(clear_color);
            sys::sceGuClearDepth(0);
            sys::sceGuClear(ClearBuffer::COLOR_BUFFER_BIT | ClearBuffer::DEPTH_BUFFER_BIT);
            // Fade geometry toward the frame's sky color over the final 35%
            // of the camera range. From a centered player, the radius-two
            // window reaches about 57 blocks at its corners.
            sys::sceGuFog(
                camera.far() * FOG_START_FAR_FRACTION,
                camera.far(),
                clear_color & 0x00ff_ffff,
            );
            sys::sceGuEnable(GuState::Fog);

            sys::sceGumMatrixMode(MatrixMode::Projection);
            sys::sceGumLoadIdentity();
            sys::sceGumPerspective(
                camera.fov_y_degrees(),
                camera.aspect(),
                camera.near(),
                camera.far(),
            );

            let view = psp_matrix(&camera.view_matrix()?);
            sys::sceGumMatrixMode(MatrixMode::View);
            // Load the explicit camera transform. This keeps the view matrix
            // under the same column-major contract as submitted model matrices.
            sys::sceGumLoadMatrix(&view);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
        }
        self.frame_started = Some(started);
        self.last_pass = None;
        #[cfg(feature = "render-stats")]
        {
            self.frame_pass_draw_counts = [0; 3];
        }
        Ok(())
    }

    fn draw_mesh(&mut self, mesh: MeshHandle, model: &Matrix4) -> PlatformResult<()> {
        if self.frame_started.is_none() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let slot = self.mesh_slot(mesh)?;
        let pass = slot.pass.expect("validated mesh slot has a pass");
        if self.last_pass.is_some_and(|last| pass < last) {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let texture = slot
            .texture
            .map(|handle| self.texture_slot(handle))
            .transpose()?;
        let vertex_ptr = slot.vertices.as_ptr();
        let vertex_count = slot.vertex_count;
        let texture_vram_base = self.texture_vram_base;
        let texture_info = texture.map(|slot| {
            (
                texture_vram_base.wrapping_add(slot.vram_offset as usize),
                slot.width,
                slot.height,
                slot.stride_pixels,
                slot.format.expect("validated texture slot has a format"),
            )
        });
        let texture_binding_changed = slot
            .texture
            .is_some_and(|handle| self.texture_binding_cache.update(handle, pass));
        let model = psp_matrix(model);

        // SAFETY: vertex_ptr refers to owned, aligned main-RAM storage written
        // back before submission. Texture pointers refer to eDRAM slots bounded
        // by the checked framebuffer texture arena. Render submission is fenced.
        unsafe {
            if self.last_pass != Some(pass) {
                match pass {
                    RenderPass::Opaque => {
                        sys::sceGuDepthMask(0);
                        sys::sceGuDisable(GuState::Blend);
                        sys::sceGuDisable(GuState::AlphaTest);
                    }
                    RenderPass::Cutout => {
                        sys::sceGuDepthMask(0);
                        sys::sceGuDisable(GuState::Blend);
                        // Java 1.5.2 uses GL_GREATER with an alpha reference of
                        // 0.1. The PSP GU takes an 8-bit reference; 25 keeps
                        // the same accepted integer alpha range.
                        sys::sceGuAlphaFunc(AlphaFunc::Greater, 25, 0xff);
                        sys::sceGuEnable(GuState::AlphaTest);
                    }
                    RenderPass::Translucent => {
                        // Preserve opaque depth while allowing already-sorted
                        // translucent geometry to blend over it.
                        sys::sceGuDepthMask(1);
                        sys::sceGuDisable(GuState::AlphaTest);
                        sys::sceGuBlendFunc(
                            BlendOp::Add,
                            BlendFactor::SrcAlpha,
                            BlendFactor::OneMinusSrcAlpha,
                            0,
                            0,
                        );
                        sys::sceGuEnable(GuState::Blend);
                    }
                }
            }
            if let Some((pixels, width, height, stride, format)) = texture_info {
                sys::sceGuEnable(GuState::Texture2D);
                if texture_binding_changed {
                    sys::sceGuTexMode(psp_texture_format(format), 0, 0, 0);
                    sys::sceGuTexImage(
                        MipmapLevel::None,
                        i32::from(width),
                        i32::from(height),
                        i32::from(stride),
                        pixels.cast(),
                    );
                    let texture_effect = if pass == RenderPass::Translucent {
                        TextureEffect::Modulate
                    } else {
                        TextureEffect::Replace
                    };
                    sys::sceGuTexFunc(texture_effect, TextureColorComponent::Rgba);
                    sys::sceGuTexFilter(TextureFilter::Nearest, TextureFilter::Nearest);
                    sys::sceGuTexScale(1.0, 1.0);
                    sys::sceGuTexOffset(0.0, 0.0);
                    sys::sceGuTexFlush();
                }
            } else {
                sys::sceGuDisable(GuState::Texture2D);
            }
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadMatrix(&model);
            sys::sceGumDrawArray(
                GuPrimitive::Triangles,
                VertexType::TEXTURE_32BITF | VertexType::COLOR_8888 | VertexType::VERTEX_32BITF,
                vertex_count as i32,
                ptr::null(),
                vertex_ptr.cast(),
            );
        }
        #[cfg(feature = "render-stats")]
        {
            let pass_index = match pass {
                RenderPass::Opaque => 0,
                RenderPass::Cutout => 1,
                RenderPass::Translucent => 2,
            };
            self.frame_pass_draw_counts[pass_index] =
                self.frame_pass_draw_counts[pass_index].saturating_add(1);
        }
        self.last_pass = Some(pass);
        Ok(())
    }

    fn submit_frame(&mut self) -> PlatformResult<FrameMetrics> {
        let started = self
            .frame_started
            .take()
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        // SAFETY: sceGuFinish closes the direct list. The SDK uses its
        // uncached list alias; Wait ensures GE completion before next reuse.
        // The pinned sceGuSwapBuffers hardcodes Immediate mode, which PPSSPP
        // rejects while a framebuffer change is latched. Use explicit
        // NextFrame mode and alternate the already checked eDRAM offsets.
        unsafe {
            let list_bytes = sys::sceGuFinish();
            #[cfg(feature = "render-stats")]
            {
                self.last_command_list_bytes = list_bytes;
            }
            if list_bytes < 0 || list_bytes as usize > size_of::<[u32; COMMAND_LIST_WORDS]>() {
                #[cfg(feature = "render-stats")]
                psp::dprintln!(
                    "RUSTCRAFT_GU_LIST_ERROR bytes={} capacity={} pass_draws={:?}",
                    list_bytes,
                    size_of::<[u32; COMMAND_LIST_WORDS]>(),
                    self.frame_pass_draw_counts
                );
                return Err(error(
                    Operation::Render,
                    ErrorKind::InvalidValue,
                    list_bytes,
                ));
            }
            sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            sys::sceDisplayWaitVblankStart();
            let direct_vram = sys::sceGeEdramGetAddr().cast::<u8>();
            let new_display = direct_vram.add(self.draw_offset as usize);
            sys::sceDisplaySetFrameBuf(
                new_display,
                usize::from(FRAME_STRIDE),
                DisplayPixelFormat::Psm5650,
                DisplaySetBufSync::NextFrame,
            );
            core::mem::swap(&mut self.draw_offset, &mut self.display_offset);
        }
        let elapsed = self
            .clock
            .now_micros()?
            .checked_sub(started)
            .ok_or_else(|| error(Operation::Render, ErrorKind::ClockRegression, 0))?;
        self.metrics.record_frame(elapsed)?;
        #[cfg(feature = "framebuffer-snapshot")]
        if self.framebuffer_snapshot_requested {
            self.save_framebuffer_snapshot()?;
            self.framebuffer_snapshot_requested = false;
        }
        Ok(self.metrics)
    }
}

impl<
    const MESHES: usize,
    const VERTICES_PER_MESH: usize,
    const TEXTURES: usize,
    const TEXTURE_BYTES: usize,
> Drop for PspRenderer<MESHES, VERTICES_PER_MESH, TEXTURES, TEXTURE_BYTES>
{
    fn drop(&mut self) {
        // SAFETY: Drop runs after all frame submissions have been synchronously
        // completed; this renderer owns the one active GU context.
        unsafe {
            sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            sys::sceGuDisplay(false);
            sys::sceGuTerm();
        }
    }
}

/// PSP hardware audio channel adapter. Long blocks are split into bounded
/// 256-frame writes; a short final block is zero-padded for the hardware API.
pub struct PspAudio {
    channel: AudioChannel,
    scratch: [i16; AUDIO_FRAMES * 2],
}

impl PspAudio {
    pub fn new() -> PlatformResult<Self> {
        let channel = AudioChannel::reserve(AUDIO_FRAMES as i32, AudioFormat::Stereo)
            .map_err(|failure| error(Operation::Audio, ErrorKind::Backend, failure.0))?;
        Ok(Self {
            channel,
            scratch: [0; AUDIO_FRAMES * 2],
        })
    }
}

impl Audio for PspAudio {
    fn queue_pcm(&mut self, block: Pcm16Block<'_>) -> PlatformResult<()> {
        if block.sample_rate() != AUDIO_RATE {
            return Err(error(Operation::Audio, ErrorKind::Unsupported, 0));
        }
        let channels = block.channels().count();
        let mut frame_start = 0;
        while frame_start < block.frame_count() {
            self.scratch.fill(0);
            let frames = (block.frame_count() - frame_start).min(AUDIO_FRAMES);
            for frame in 0..frames {
                let source = (frame_start + frame) * channels;
                let left = block.samples()[source];
                let right = if channels == 2 {
                    block.samples()[source + 1]
                } else {
                    left
                };
                self.scratch[frame * 2] = left;
                self.scratch[frame * 2 + 1] = right;
            }
            self.channel
                .output_blocking(0x6000, &self.scratch)
                .map_err(|failure| error(Operation::Audio, ErrorKind::Backend, failure.0))?;
            frame_start += frames;
        }
        Ok(())
    }
}

fn next_generation(generation: u16) -> u16 {
    let next = generation.wrapping_add(1);
    if next == 0 { 1 } else { next }
}

fn psp_matrix(matrix: &Matrix4) -> ScePspFMatrix4 {
    ScePspFMatrix4 {
        x: ScePspFVector4 {
            x: matrix.0[0],
            y: matrix.0[1],
            z: matrix.0[2],
            w: matrix.0[3],
        },
        y: ScePspFVector4 {
            x: matrix.0[4],
            y: matrix.0[5],
            z: matrix.0[6],
            w: matrix.0[7],
        },
        z: ScePspFVector4 {
            x: matrix.0[8],
            y: matrix.0[9],
            z: matrix.0[10],
            w: matrix.0[11],
        },
        w: ScePspFVector4 {
            x: matrix.0[12],
            y: matrix.0[13],
            z: matrix.0[14],
            w: matrix.0[15],
        },
    }
}

fn psp_texture_format(format: TextureFormat) -> TexturePixelFormat {
    match format {
        TextureFormat::Rgba8888 => TexturePixelFormat::Psm8888,
        TextureFormat::Rgb5650 => TexturePixelFormat::Psm5650,
    }
}
