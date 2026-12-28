//! PSP GU/GUM rendering and bounded PCM output.

use alloc::vec::Vec;
use core::{ffi::c_void, mem::size_of, ptr};

use crate::{display_pages::DisplayPages, vram_address::uncached_pointer};
#[cfg(feature = "framebuffer-snapshot")]
use crate::vram_address::physical_address;
use psp::{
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
    MeshHandle, Operation, Pcm16Block, PlatformError, PlatformResult, RenderPass,
    RenderPassSequence, RenderVertex, Renderer, TextureBindingCache, TextureData, TextureFormat,
    TextureHandle, TextureRegionData, select_reusable_capacity_slot,
};
#[cfg(feature = "framebuffer-snapshot")]
use rustcraft_platform_api::{OpenOptions, Storage, encode_u16_frame_top_down, write_all};

const SCREEN_WIDTH: u16 = 480;
const SCREEN_HEIGHT: u16 = 272;
const FRAME_STRIDE: u16 = 512;
const SURFACE_ALIGNMENT: u32 = 16;
// The renderer can issue up to 2,012 mesh draws in one frame (batched world
// sections plus overlays). Reserve 96 GE words per draw, plus setup/finish headroom.
// The per-draw preflight below prevents the PSP SDK's unchecked command writer
// from running past this allocation.
const COMMAND_LIST_WORDS: usize = 212_992;
const DRAW_COMMAND_WORD_BUDGET: usize = 96;
const COMMAND_LIST_TAIL_WORD_BUDGET: usize = 8;
const AUDIO_FRAMES: usize = 256;
const AUDIO_RATE: u32 = 44_100;
const FOG_START_FAR_FRACTION: f32 = 0.65;

fn error(operation: Operation, kind: ErrorKind, code: i32) -> PlatformError {
    PlatformError::new(operation, kind, code)
}

fn wait_for_vblank() -> PlatformResult<()> {
    // SAFETY: this display call takes no pointers and blocks the current thread.
    let result = unsafe { sys::sceDisplayWaitVblankStart() };
    if result < 0 {
        return Err(error(Operation::Render, ErrorKind::Backend, result));
    }
    Ok(())
}

struct MeshSlot {
    vertices: Vec<RenderVertex>,
    vertex_count: usize,
    texture: Option<TextureHandle>,
    pass: Option<RenderPass>,
    generation: u32,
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
    generation: u32,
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
    command_list: Vec<psp::Align16<[u32; 4]>>,
    meshes: Vec<MeshSlot>,
    textures: Vec<TextureSlot>,
    texture_vram_base: *mut u8,
    texture_arena_bytes: u32,
    framebuffer: FramebufferLayout,
    pages: DisplayPages,
    clock: crate::PspMonotonicClock,
    frame_started: Option<u64>,
    metrics: FrameMetrics,
    pass_order: RenderPassSequence,
    texture_binding_cache: TextureBindingCache,
    #[cfg(feature = "render-stats")]
    frame_pass_draw_counts: [u32; 3],
    #[cfg(any(feature = "render-stats", feature = "framebuffer-snapshot"))]
    last_command_list_bytes: i32,
}

/// State of the PSP display path at the instant a framebuffer snapshot was
/// captured. This is diagnostic evidence only; it does not change presentation.
#[cfg(feature = "framebuffer-snapshot")]
#[derive(Clone, Copy, Debug)]
pub struct FramebufferAudit {
    pub expected_display_offset: u32,
    pub actual_display_offset: u32,
    pub draw_offset: u32,
    pub buffer_width_pixels: usize,
    pub pixel_format: DisplayPixelFormat,
    pub last_command_list_bytes: i32,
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
            // GU packs the count into the low 16 bits of the primitive command.
            || VERTICES_PER_MESH > usize::from(u16::MAX)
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

        let mut command_list = Vec::new();
        command_list
            .try_reserve_exact(COMMAND_LIST_WORDS / 4)
            .map_err(|_| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        command_list.resize(COMMAND_LIST_WORDS / 4, psp::Align16([0; 4]));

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
        let texture_vram_direct = unsafe { sys::sceGeEdramGetAddr() };
        if texture_vram_direct.is_null() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        // CPU writes to eDRAM must bypass D-cache. The GE command builder later
        // strips the segment bits and encodes the same physical texture offset.
        let texture_vram_base = uncached_pointer(texture_vram_direct);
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
            command_list,
            meshes,
            textures,
            texture_vram_base,
            texture_arena_bytes,
            framebuffer,
            pages: DisplayPages::new(
                framebuffer.front_color_offset(),
                framebuffer.back_color_offset(),
            ),
            clock: crate::PspMonotonicClock::new(crate::PspClock),
            frame_started: None,
            metrics: FrameMetrics::default(),
            pass_order: RenderPassSequence::new(),
            texture_binding_cache: TextureBindingCache::new(),
            #[cfg(feature = "render-stats")]
            frame_pass_draw_counts: [0; 3],
            #[cfg(any(feature = "render-stats", feature = "framebuffer-snapshot"))]
            last_command_list_bytes: 0,
        };
        renderer.initialize_gu();
        wait_for_vblank()?;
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
                .saturating_add(
                    self.command_list
                        .capacity()
                        .saturating_mul(size_of::<psp::Align16<[u32; 4]>>()),
                )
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
        self.pass_order.begin_group();
        Ok(())
    }

    #[cfg(feature = "render-stats")]
    pub fn render_debug_stats(&self) -> (i32, usize, [u32; 3]) {
        (
            self.last_command_list_bytes,
            COMMAND_LIST_WORDS * size_of::<u32>(),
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
    pub fn capture_current_framebuffer_snapshot(
        &self,
        path: &str,
    ) -> PlatformResult<FramebufferAudit> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        self.save_framebuffer_snapshot(path)
    }

    #[cfg(feature = "framebuffer-snapshot")]
    fn save_framebuffer_snapshot(&self, path: &str) -> PlatformResult<FramebufferAudit> {
        use crate::framebuffer_snapshot::SNAPSHOT_HEADER;

        let mut display_buffer = ptr::null_mut::<c_void>();
        let mut buffer_width = 0_usize;
        let mut pixel_format = DisplayPixelFormat::Psm5650;
        // SAFETY: The output pointers are valid locals. Query the currently
        // displayed surface immediately: waiting for VBlank here could latch
        // a different buffer after the user presses SELECT, losing the frame
        // that showed the reported display artifact. No new frame is submitted
        // until this synchronous snapshot returns.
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

        let width = usize::from(SCREEN_WIDTH);
        let height = usize::from(SCREEN_HEIGHT);
        let output_bytes = width
            .checked_mul(height)
            .and_then(|pixels| pixels.checked_mul(size_of::<u16>()))
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let source_pixels = buffer_width
            .checked_mul(height)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let source_bytes = source_pixels
            .checked_mul(size_of::<u16>())
            .and_then(|bytes| u32::try_from(bytes).ok())
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let edram_physical = physical_address(self.texture_vram_base as u32);
        let display_physical = physical_address(display_buffer as u32);
        let display_offset = display_physical
            .checked_sub(edram_physical)
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        if display_physical & 1 != 0
            || self
                .framebuffer
                .color_surface_offset(display_offset, source_bytes)
                .is_none()
        {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let mut frame_bytes = Vec::new();
        frame_bytes
            .try_reserve_exact(output_bytes)
            .map_err(|_| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        frame_bytes.resize(output_bytes, 0);
        // SAFETY: The display API returned one of our two aligned PSM5650
        // surfaces, and the complete 512x272 span was checked against the
        // framebuffer layout above. Normalize the PSP address to physical
        // memory and read it through the cache-through alias.
        unsafe {
            let cache_through = uncached_pointer(display_physical as usize as *mut u16);
            let source = core::slice::from_raw_parts(cache_through.cast_const(), source_pixels);
            encode_u16_frame_top_down(source, buffer_width, width, height, &mut frame_bytes)
                .map_err(|encode_error| {
                    let kind =
                        if encode_error == rustcraft_platform_api::U16FrameEncodeError::Overflow {
                            ErrorKind::Overflow
                        } else {
                            ErrorKind::InvalidValue
                        };
                    error(Operation::Render, kind, 0)
                })?;
        }

        let mut storage = crate::PspStorage;
        let file = storage.open(
            path,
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
            write_all(&mut storage, file, &frame_bytes)?;
            storage.flush(file)
        })();
        let close_result = storage.close(file);
        write_result?;
        close_result?;
        psp::dprintln!(
            "RUSTCRAFT_FRAMEBUFFER_SNAPSHOT path={} width={} height={} stride={} format=psm5650 expected_offset={} actual_offset={} draw_offset={} command_bytes={}",
            path,
            SCREEN_WIDTH,
            SCREEN_HEIGHT,
            FRAME_STRIDE,
            self.pages.displayed(),
            display_offset,
            self.pages.draw(),
            self.last_command_list_bytes
        );
        Ok(FramebufferAudit {
            expected_display_offset: self.pages.displayed(),
            actual_display_offset: display_offset,
            draw_offset: self.pages.draw(),
            buffer_width_pixels: buffer_width,
            pixel_format,
            last_command_list_bytes: self.last_command_list_bytes,
        })
    }

    fn initialize_gu(&mut self) {
        // SAFETY: This renderer is the sole GU/eDRAM owner in the diagnostic.
        // All framebuffer offsets were checked against sceGeEdramGetSize.
        unsafe {
            sys::sceGuInit();
            sys::sceGuStart(
                GuContextType::Direct,
                self.command_list
                    .as_mut_ptr()
                    .cast::<u32>()
                    .cast::<c_void>(),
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
            // sceGuDisplay(true) below exposes the configured back page before
            // the first game frame is submitted. Initialize both color pages
            // first so cold launches cannot scan out stale eDRAM contents.
            sys::sceGuDepthMask(0);
            sys::sceGuClearColor(0);
            sys::sceGuClearDepth(0);
            for offset in self.framebuffer.color_surface_offsets() {
                sys::sceGuDrawBuffer(
                    DisplayPixelFormat::Psm5650,
                    offset as *mut c_void,
                    i32::from(FRAME_STRIDE),
                );
                sys::sceGuClear(ClearBuffer::COLOR_BUFFER_BIT | ClearBuffer::DEPTH_BUFFER_BIT);
            }
            // The first rendered frame targets the front page, matching the
            // Rust-side draw_offset initialized above.
            sys::sceGuDrawBuffer(
                DisplayPixelFormat::Psm5650,
                self.framebuffer.front_color_offset() as *mut c_void,
                i32::from(FRAME_STRIDE),
            );
            sys::sceGuFinish();
            sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            sys::sceGuDisplay(true);
        }
    }

    fn ensure_command_list_room(&self, words: usize) -> PlatformResult<()> {
        // The pinned PSP binding implements sceGuCheckList as a word count.
        // Check before emitting commands because sceGuDrawArray and other GU
        // helpers append through an unchecked raw pointer.
        let used_words = unsafe { sys::sceGuCheckList() };
        let used_words = usize::try_from(used_words)
            .map_err(|_| error(Operation::Render, ErrorKind::InvalidValue, used_words))?;
        let required_words = used_words
            .checked_add(words)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        if required_words > COMMAND_LIST_WORDS {
            return Err(error(
                Operation::Render,
                ErrorKind::BudgetExceeded,
                i32::try_from(used_words).unwrap_or(i32::MAX),
            ));
        }
        Ok(())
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
            .find(|(_, slot)| slot.format.is_none() && slot.generation != 0)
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

    fn update_texture_region(
        &mut self,
        texture: TextureHandle,
        region: TextureRegionData<'_>,
    ) -> PlatformResult<()> {
        if self.frame_started.is_some() {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let slot = self.texture_slot(texture)?;
        let format = slot
            .format
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        region.validate_for_texture(slot.width, slot.height, format)?;

        let bytes_per_pixel = format.bytes_per_pixel();
        let source_row_bytes = region.row_bytes();
        let destination_row_bytes = usize::from(slot.stride_pixels)
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let destination_x = usize::from(region.x())
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let region_height = usize::from(region.height());
        let destination_y = usize::from(region.y())
            .checked_mul(destination_row_bytes)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let first_destination = usize::try_from(slot.vram_offset)
            .ok()
            .and_then(|offset| offset.checked_add(destination_y))
            .and_then(|offset| offset.checked_add(destination_x))
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let last_row_offset = (region_height - 1)
            .checked_mul(destination_row_bytes)
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let final_destination = first_destination
            .checked_add(last_row_offset)
            .and_then(|offset| offset.checked_add(source_row_bytes))
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        let slot_end = usize::try_from(slot.vram_offset)
            .ok()
            .and_then(|offset| offset.checked_add(slot.byte_len))
            .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
        if final_destination > slot_end {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }

        let texture_vram_base = self.texture_vram_base;
        let source = region.pixels();
        for row in 0..region_height {
            let source_offset = row
                .checked_mul(source_row_bytes)
                .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
            let destination_offset = first_destination
                .checked_add(
                    row.checked_mul(destination_row_bytes)
                        .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?,
                )
                .ok_or_else(|| error(Operation::Render, ErrorKind::Overflow, 0))?;
            // SAFETY: region validation plus checked row offsets prove every
            // source and destination slice is within its supplied/owned extent.
            // The GE list is finished before this method is called.
            unsafe {
                ptr::copy_nonoverlapping(
                    source.as_ptr().add(source_offset),
                    texture_vram_base.add(destination_offset),
                    source_row_bytes,
                );
            }
        }
        self.texture_binding_cache.invalidate();
        Ok(())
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
        let index = select_reusable_capacity_slot(
            self.meshes.iter().enumerate().map(|(index, slot)| {
                (
                    index,
                    slot.pass.is_none() && slot.generation != 0,
                    slot.vertices.capacity(),
                )
            }),
            mesh.vertices().len(),
        )
            .ok_or_else(|| error(Operation::Render, ErrorKind::BudgetExceeded, 0))?;
        let slot = &mut self.meshes[index];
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
        // A failed wait in submit_frame can leave a flip scheduled. Complete
        // it before issuing anything that writes to the next draw page.
        self.pages.wait_for_pending(wait_for_vblank)?;
        let started = self.clock.now_micros()?;
        let view = psp_matrix(&camera.view_matrix()?);
        // SAFETY: The list is 16-byte aligned and was synchronized before its
        // previous reuse. rust-psp maps its GU command list to the uncached
        // KSEG1 alias; uploaded mesh/texture data uses explicit writeback.
        unsafe {
            sys::sceGuStart(
                GuContextType::Direct,
                self.command_list
                    .as_mut_ptr()
                    .cast::<u32>()
                    .cast::<c_void>(),
            );
            sys::sceGuDrawBuffer(
                DisplayPixelFormat::Psm5650,
                self.pages.draw() as *mut c_void,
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

            sys::sceGumMatrixMode(MatrixMode::View);
            // Load the explicit camera transform. This keeps the view matrix
            // under the same column-major contract as submitted model matrices.
            sys::sceGumLoadMatrix(&view);
            sys::sceGumMatrixMode(MatrixMode::Model);
            sys::sceGumLoadIdentity();
        }
        self.frame_started = Some(started);
        self.pass_order.begin_group();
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
        self.ensure_command_list_room(DRAW_COMMAND_WORD_BUDGET + COMMAND_LIST_TAIL_WORD_BUDGET)?;
        let slot = self.mesh_slot(mesh)?;
        let pass = slot.pass.expect("validated mesh slot has a pass");
        if !self.pass_order.allows(pass) {
            return Err(error(Operation::Render, ErrorKind::InvalidValue, 0));
        }
        let texture = slot
            .texture
            .map(|handle| self.texture_slot(handle))
            .transpose()?;
        let vertex_ptr = slot.vertices.as_ptr();
        let vertex_count = i32::try_from(slot.vertex_count)
            .map_err(|_| error(Operation::Render, ErrorKind::Overflow, 0))?;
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
            if self.pass_order.current() != Some(pass) {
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
                vertex_count,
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
        self.pass_order.record(pass);
        Ok(())
    }

    fn submit_frame(&mut self) -> PlatformResult<FrameMetrics> {
        let started = self
            .frame_started
            .take()
            .ok_or_else(|| error(Operation::Render, ErrorKind::InvalidValue, 0))?;
        // SAFETY: sceGuFinish closes the direct list. The SDK uses its
        // uncached list alias; Wait ensures GE completion before next reuse.
        // Queue the page flip before waiting for VBlank. NextFrame means the
        // next VSync; waiting first would defer the flip one extra frame and
        // let the next render pass overwrite the still-displayed surface.
        unsafe {
            let list_bytes = sys::sceGuFinish();
            sys::sceGuSync(GuSyncMode::Finish, GuSyncBehavior::Wait);
            #[cfg(any(feature = "render-stats", feature = "framebuffer-snapshot"))]
            {
                self.last_command_list_bytes = list_bytes;
            }
            if list_bytes < 0 || list_bytes as usize > COMMAND_LIST_WORDS * size_of::<u32>() {
                #[cfg(feature = "render-stats")]
                psp::dprintln!(
                    "RUSTCRAFT_GU_LIST_ERROR bytes={} capacity={} pass_draws={:?}",
                    list_bytes,
                    COMMAND_LIST_WORDS * size_of::<u32>(),
                    self.frame_pass_draw_counts
                );
                return Err(error(
                    Operation::Render,
                    ErrorKind::InvalidValue,
                    list_bytes,
                ));
            }
            // Pass the scanout buffer through the cache-through alias used by
            // the pinned PSP SDK framebuffer/debug implementations.
            let new_display = self.texture_vram_base.add(self.pages.draw() as usize);
            let set_result = sys::sceDisplaySetFrameBuf(
                new_display.cast_const(),
                usize::from(FRAME_STRIDE),
                DisplayPixelFormat::Psm5650,
                DisplaySetBufSync::NextFrame,
            );
            let set_error = set_result as i32;
            if set_error < 0 {
                return Err(error(Operation::Render, ErrorKind::Backend, set_error));
            }
        }
        self.pages.queued();
        self.pages.wait_for_pending(wait_for_vblank)?;
        let elapsed = self
            .clock
            .now_micros()?
            .checked_sub(started)
            .ok_or_else(|| error(Operation::Render, ErrorKind::ClockRegression, 0))?;
        self.metrics.record_frame(elapsed)?;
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
        // SAFETY: This renderer owns the active GU context. End any frame
        // abandoned before submission so the GE can reach the end of the list.
        // The frame buffers and mesh storage stay live until after the fence.
        unsafe {
            if self.frame_started.take().is_some() {
                sys::sceGuFinish();
            }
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

fn next_generation(generation: u32) -> u32 {
    // Zero retires an exhausted slot so a released handle never becomes valid
    // again within the same renderer instance.
    generation.checked_add(1).unwrap_or(0)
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
