//! Interactive PSP world runner for imported saves, seeded terrain and diagnostics.

use crate::mesh_edit_queue::{MeshLightmapSnapshot, pending_mesh_should_yield_to_edit};
use crate::render_layer_mode::RenderLayerMode;
use alloc::{boxed::Box, string::String, vec::Vec};
use core::{fmt, fmt::Write, sync::atomic::{AtomicI32, Ordering}};

use rustcraft_core::{
    ActionStream, ActionStreamError, InputAction, PlayerActionEdge, SemanticButton,
    TickButtonInput, TickClock, TickClockError, WorldClock,
    block_interaction::{
        PlayerInteractionAction, PlayerInteractionInput, SURVIVAL_BLOCK_REACH,
        player_interaction_tick_with_stop_on_liquid, prepare_break_chunk_block,
        prepare_creative_bucket_action, prepare_place_chunk_block,
    },
    blocks::BlockState,
    chunk_mesh::{
        ChunkMesh, ChunkMeshError, ChunkMeshYRange, mesh_sections_affected_by_light_changes,
        section_may_depend_on_block_edit,
    },
    chunks::{
        BlockQuery, ChangedLightSections, ChunkBlockWrite, ChunkError, ChunkHandle,
        ChunkLifecycle, ChunkStore,
        ChunkStoreConfig, DirtyLightScheduler, GenerationOutcome, LightChannel,
        LightSectionUpdate, block_edit_may_change_block_light,
        can_skip_block_light_rebuild_for_edit,
    },
    creative_world_menu::{CreativeWorldDecision, CreativeWorldMenu},
    debug_world::{ChunkBackedDebugScene, CollisionQueryError},
    dropped_items::{DroppedItemError, DroppedItemPool, PLAYER_DROP_PICKUP_DELAY_TICKS},
    fluids::{
        FluidCommitError, FluidTick, FluidTickQueue, FluidTickRequest, FlowError,
        commit_fluid_block_batch, commit_fluid_tick_batch, fluid_tick_delay, flow_tick,
        lava_contact, plan_fluid_change,
    },
    gui_raster::{RgbaRect, merge_rgba8888_runs},
    inventory::{
        BucketKind, CREATIVE_CATALOG, CreativeHotbar, CreativeInventory,
        CreativeInventoryAction, CreativeInventorySelection, CreativeInventoryTab,
        HOTBAR_SLOT_COUNT, ItemKind, ItemStack,
    },
    inventory_render::InventoryWidgetInvalidation,
    java_compat::JavaRandom,
    lightmap::{LightmapInputs, build_legacy_lightmap},
    math::{Aabb, DVec3},
    player::{PlayerController, PlayerError, PlayerInput},
    streaming::{
        ChunkWindow, MeshReplacementError, MeshReplacementStage, StreamingStep, StreamingTransition,
    },
    texture_atlas::{
        HOTBAR_BACKGROUND_RECT, HOTBAR_SELECTED_RECT, HOTBAR_SLOT_SPACING, HotbarBlockFace,
        LiquidTextureAnimation, TEXTURE_ATLAS_BYTES, TEXTURE_ATLAS_HEIGHT, TEXTURE_ATLAS_WIDTH,
        TextureTile, project_legacy_152_item_block_vertex,
    },
    world::{BlockPos, ChunkPos, RegionPos},
    world_weather::WorldWeather,
    worldgen::{
        LegacyWorldType,
        terrain::{
            LegacyOverworldGenerator, PendingChunkGeneration, TerrainGenerationError,
        },
    },
};
#[cfg(feature = "mesh-profile")]
use rustcraft_core::chunk_mesh::{
    MeshBuildProfile, MeshBuildProfileScope, MeshBuildProfiler,
};
use rustcraft_platform_api::{
    Buttons, Camera, Clock, Diagnostics, ErrorKind, FrameMetrics, HeapAccounting, InputState,
    InputTracker, IntervalTimer, Lifecycle, LifecycleEvents, Matrix4, MeshData, MonotonicClock,
    OpenOptions, Operation, PlatformError, PlatformResult, RenderPass, RenderVertex, Renderer,
    SeekFrom, Storage, TextureData, TextureFormat, TextureRegionData,
    input_mapper::{ControllerMapper, InputContext},
    read_exact, write_all,
};
use rustcraft_platform_psp::{
    PspClock, PspDiagnostics, PspInput, PspLifecycle, PspRenderer, PspStorage,
};
use rustcraft_save_anvil::{
    CachedRegion, ChunkImportError, CompressionLimits, CreativeWorldCatalog, CreativeWorldSlot,
    CreativeWorldSlots, LegacyChunkBlockArrays, LegacyChunkNbtMetadata, LegacyPlayerInventory,
    LegacyPlayerItemStack, LegacyPlayerMotionState, LegacyPlayerSaveState, LegacyRegionPaths,
    LegacyScheduledBlockTick, LegacySectionBlockArrays, LegacySectionLightArrays,
    LegacySkylightChunk, LegacyWorldData, LegacyWorldPaths, LegacyWorldTime, NbtLimits, NbtString,
    RegionFile, RegionLimits, RegionWriteJob, RegionWriteLimits, ResidentBlockLightError,
    ResidentBlockLightRebuild, WorldDirectoryError, build_legacy_chunk_nbt, export_chunk_block_arrays,
    export_chunk_light_arrays, import_region_chunk, legacy_152_block_light_properties,
    prepare_chunk_write, read_region_snapshot_recovering, rebuild_legacy_height_map,
    rebuild_legacy_skylight, rebuild_legacy_skylight_chunks, region_cache_hit, replace_region_cache,
    rewrite_runtime_chunk_with_fluid_ticks,
};
#[cfg(feature = "diagnostic-long-log")]
use rustcraft_save_anvil::prepare_chunk_write_with_timing;

const CHUNK_WINDOW_RADIUS: u8 = 2;
const CHUNK_WINDOW_SIDE: usize = CHUNK_WINDOW_RADIUS as usize * 2 + 1;
const CHUNK_WINDOW_CHUNKS: usize = CHUNK_WINDOW_SIDE * CHUNK_WINDOW_SIDE;
const STREAM_STEP_CHUNKS: usize = CHUNK_WINDOW_SIDE;
const RESIDENT_CHUNKS: usize = CHUNK_WINDOW_CHUNKS + STREAM_STEP_CHUNKS;
const GENERATED_WORLDGEN_WORK_UNITS_PER_FRAME: usize = 16;
const RESIDENT_LIGHT_SECTIONS: usize = RESIDENT_CHUNKS * 16;
const RESIDENT_LIGHT_BYTES: usize = 1024 * 1024;
const LIGHT_REBUILD_REGIONS_PER_FRAME: usize = 1;
const LIGHT_REBUILD_WORK_PER_FRAME: usize = 16_384;
// A block edit can affect at most four chunks by two vertical sections with
// the current radius-two mesh dependency rule.
const MAX_EDIT_MESH_PRIORITY_SECTIONS: usize = 16;
const MAX_FLUID_TICK_BLOCK_WRITES: usize = 35;
const MAX_FLUID_TICK_REQUESTS: usize = 35;
// Nearby sections can have expensive layers. Let all sections affected by an
// edit consume extra work, and cap that extra frame time to keep input usable.
const EDIT_MESH_Y_LAYERS_PER_FRAME: u8 = 1;
const EDIT_MESH_PRIORITY_BUDGET_MICROS: u64 = 4_000;
const RENDER_MESH_VERTEX_BUDGET: usize = RENDERER_VERTICES / 3 * 3;
const CHUNK_MESH_VERTEX_BUDGET: usize = RENDER_MESH_VERTEX_BUDGET * 3;
const CHUNK_STORE_SECTION_BYTE_BUDGET: usize = 8192;
const WORLD_MESH_BATCHES_PER_SECTION: usize = 5;
const STREAM_MESH_SLICE_TRANSIENT_BUDGET: u64 = 1024 * 1024;
const STREAM_REGION_APPEND_BYTES_PER_FRAME: usize = 4096;
const SAVED_WORLD_MESHES: usize = CHUNK_WINDOW_CHUNKS * 16 * WORLD_MESH_BATCHES_PER_SECTION;
const RENDERER_MESHES: usize = SAVED_WORLD_MESHES + 9 + 3;
const RENDERER_VERTICES: usize = 8192;

/// Last startup/runtime mesh failure, copied to DIAG when the app unwinds.
/// The renderer exits immediately after startup errors, so logging only to the
/// transient PSP debug screen loses the useful chunk/pass context.
struct MeshFailureRecord {
    stage: AtomicI32,
    code: AtomicI32,
    chunk_x: AtomicI32,
    chunk_z: AtomicI32,
    section_y: AtomicI32,
    pass: AtomicI32,
    vertices: AtomicI32,
}

static MESH_FAILURE: MeshFailureRecord = MeshFailureRecord {
    stage: AtomicI32::new(0),
    code: AtomicI32::new(0),
    chunk_x: AtomicI32::new(0),
    chunk_z: AtomicI32::new(0),
    section_y: AtomicI32::new(0),
    pass: AtomicI32::new(-1),
    vertices: AtomicI32::new(0),
};

impl MeshFailureRecord {
    fn clear(&self) {
        self.stage.store(0, Ordering::Relaxed);
        self.code.store(0, Ordering::Relaxed);
        self.chunk_x.store(0, Ordering::Relaxed);
        self.chunk_z.store(0, Ordering::Relaxed);
        self.section_y.store(0, Ordering::Relaxed);
        self.pass.store(-1, Ordering::Relaxed);
        self.vertices.store(0, Ordering::Relaxed);
    }

    fn record(
        &self,
        stage: i32,
        code: i32,
        position: ChunkPos,
        section_y: u8,
        pass: i32,
        vertices: usize,
    ) {
        self.code.store(code, Ordering::Relaxed);
        self.chunk_x.store(position.x, Ordering::Relaxed);
        self.chunk_z.store(position.z, Ordering::Relaxed);
        self.section_y.store(i32::from(section_y), Ordering::Relaxed);
        self.pass.store(pass, Ordering::Relaxed);
        self.vertices.store(vertices.min(i32::MAX as usize) as i32, Ordering::Relaxed);
        self.stage.store(stage, Ordering::Relaxed);
    }

    fn take(&self) -> Option<[i32; 7]> {
        let stage = self.stage.swap(0, Ordering::Relaxed);
        (stage != 0).then(|| [
            stage,
            self.code.load(Ordering::Relaxed),
            self.chunk_x.load(Ordering::Relaxed),
            self.chunk_z.load(Ordering::Relaxed),
            self.section_y.load(Ordering::Relaxed),
            self.pass.load(Ordering::Relaxed),
            self.vertices.load(Ordering::Relaxed),
        ])
    }
}
const RENDERER_TEXTURE_BYTES: usize = TEXTURE_ATLAS_BYTES;
const HOTBAR_TEXTURE_WIDTH: u16 = 256;
const HOTBAR_TEXTURE_HEIGHT: u16 = 64;
const HOTBAR_TEXTURE_BYTES: usize =
    HOTBAR_TEXTURE_WIDTH as usize * HOTBAR_TEXTURE_HEIGHT as usize * 4;
const CREATIVE_INVENTORY_PANEL_WIDTH: u16 = 195;
const CREATIVE_INVENTORY_PANEL_HEIGHT: u16 = 136;
const CREATIVE_INVENTORY_PANEL_BYTES: usize =
    CREATIVE_INVENTORY_PANEL_WIDTH as usize * CREATIVE_INVENTORY_PANEL_HEIGHT as usize * 4;
const CREATIVE_INVENTORY_PANEL_LEFT: f32 = (480.0 - CREATIVE_INVENTORY_PANEL_WIDTH as f32) * 0.5;
const CREATIVE_INVENTORY_PANEL_TOP: f32 = (272.0 - CREATIVE_INVENTORY_PANEL_HEIGHT as f32) * 0.5;
const CREATIVE_INVENTORY_GRID_LEFT: f32 = 8.0;
const CREATIVE_INVENTORY_GRID_TOP: f32 = 17.0;
const CREATIVE_INVENTORY_SLOT_SPACING: f32 = 18.0;
const CREATIVE_INVENTORY_HOTBAR_TOP: f32 = 112.0;
const CREATIVE_INVENTORY_TAB_WIDTH: u16 = 28;
const CREATIVE_INVENTORY_TAB_HEIGHT: u16 = 32;
const CREATIVE_INVENTORY_TAB_TEXTURE_WIDTH: u16 = 128;
const CREATIVE_INVENTORY_TAB_TEXTURE_HEIGHT: u16 = 64;
const CREATIVE_INVENTORY_TAB_TEXTURE_BYTES: usize = CREATIVE_INVENTORY_TAB_TEXTURE_WIDTH as usize
    * CREATIVE_INVENTORY_TAB_TEXTURE_HEIGHT as usize
    * 4;
const CREATIVE_INVENTORY_TABS_LEFT: f32 =
    CREATIVE_INVENTORY_PANEL_LEFT + (CREATIVE_INVENTORY_PANEL_WIDTH as f32 - 112.0) * 0.5;
const CREATIVE_INVENTORY_TABS_TOP: f32 = CREATIVE_INVENTORY_PANEL_TOP - 28.0;
const CREATIVE_INVENTORY_SCROLLBAR_LEFT: f32 = CREATIVE_INVENTORY_PANEL_LEFT + 174.0;
const CREATIVE_INVENTORY_SCROLLBAR_TOP: f32 = CREATIVE_INVENTORY_PANEL_TOP + 17.0;
const HOTBAR_BAR_WIDTH: f32 = HOTBAR_BACKGROUND_RECT[2] as f32;
const HOTBAR_BAR_HEIGHT: f32 = HOTBAR_BACKGROUND_RECT[3] as f32;
const HOTBAR_BAR_LEFT: f32 = (480.0 - HOTBAR_BAR_WIDTH) * 0.5;
const HOTBAR_BAR_TOP: f32 = -(272.0 - HOTBAR_BAR_HEIGHT);
const COLLISION_SHAPES: usize = 256;
const DROPPED_ITEM_CAPACITY: usize = 16;
const METRIC_INTERVAL_MICROS: u64 = 1_000_000;
const LOG_INTERVAL_MICROS: u64 = 5_000_000;
const RENDER_LAYER_DIAGNOSTIC_PERIOD_MICROS: u64 = 6_000_000;
const GENERATED_AUTOSAVE_INTERVAL_MICROS: u64 = 60_000_000;
#[cfg(feature = "diagnostic-long-log")]
const LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
#[cfg(not(feature = "diagnostic-long-log"))]
const LOG_MAX_BYTES: u64 = 256 * 1024;
macro_rules! savedata_path {
    ($relative:literal) => {
        concat!(
            "ms0:/PSP/SAVEDATA/",
            env!("RUSTCRAFT_SAVE_PROFILE"),
            "/",
            $relative
        )
    };
}
// The user-provided original texture pack has a stable location independent
// of the per-build save profile used to isolate worlds and diagnostics.
macro_rules! original_asset_path {
    ($relative:literal) => {
        concat!("ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/", $relative)
    };
}
const WORLD_PROFILE_DIRECTORY: &str = concat!("ms0:/PSP/SAVEDATA/", env!("RUSTCRAFT_SAVE_PROFILE"));
const DIAGNOSTIC_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RCPSF032";
const LOG_PATH: &str = concat!(
    "ms0:/PSP/SAVEDATA/RCPSF032/DIAG-",
    env!("RUSTCRAFT_BUILD_ID"),
    ".CSV"
);
const REGION_DIRECTORY: &str = savedata_path!("WORLD/region/");
const TEXTURE_ATLAS_PATH: &str = original_asset_path!("atlas.rgba");
const HOTBAR_TEXTURE_PATH: &str = original_asset_path!("hotbar.rgba");
const CREATIVE_INVENTORY_PANEL_PATH: &str = original_asset_path!("creative-inventory.rgba");
const CREATIVE_INVENTORY_TABS_PATH: &str = original_asset_path!("creative-tabs.rgba");
const LIQUID_ANIMATION_PATH: &str = original_asset_path!("liquid-frames.rgba");
const LIQUID_ANIMATION_COUNT: usize = 4;
const BUILD_ID: &str = env!("RUSTCRAFT_BUILD_ID");
const STONE: BlockState = BlockState::from_raw(1);
const GAME_INPUT_QUEUE_CAPACITY: usize = 64;
const RUNTIME_WORLD_SEED: i64 = 3;
const RUNTIME_PLAYER_NAME: &str = "RustCraft";

type HardwareRenderer = PspRenderer<RENDERER_MESHES, RENDERER_VERTICES, 2, RENDERER_TEXTURE_BYTES>;

/// Temporary renderer-only scene used to inspect PSP matrices, culling, depth,
/// viewport orientation, and chunk-relative translations in PPSSPP.
pub fn run_render_diagnostic() -> PlatformResult<()> {
    let mut renderer = Box::try_new(HardwareRenderer::new()?).map_err(|_| allocation_error())?;
    let mut plane_meshes = Vec::new();
    plane_meshes
        .try_reserve_exact(9)
        .map_err(|_| allocation_error())?;

    for chunk_z in 0..3 {
        for chunk_x in 0..3 {
            let color = if (chunk_x + chunk_z) % 2 == 0 {
                rgba(84, 143, 58, 255)
            } else {
                rgba(69, 124, 49, 255)
            };
            let vertices = diagnostic_chunk_plane(color);
            let mesh = renderer.upload_mesh(MeshData::new(&vertices, None, RenderPass::Opaque)?)?;
            let transform =
                Matrix4::translation((chunk_x * 16) as f32, 0.0, (chunk_z * 16) as f32)?;
            plane_meshes.push((mesh, transform));
        }
    }

    let mut axis_vertices = Vec::new();
    axis_vertices
        .try_reserve_exact(3 * 36)
        .map_err(|_| allocation_error())?;
    append_diagnostic_cuboid(
        &mut axis_vertices,
        [24.0, 0.05, 24.0],
        [42.0, 0.22, 24.45],
        rgba(231, 65, 58, 255),
    );
    append_diagnostic_cuboid(
        &mut axis_vertices,
        [23.78, 0.05, 24.0],
        [24.22, 0.22, 45.0],
        rgba(61, 129, 240, 255),
    );
    append_diagnostic_cuboid(
        &mut axis_vertices,
        [23.78, 0.05, 23.78],
        [24.22, 10.0, 24.22],
        rgba(66, 216, 111, 255),
    );
    let axes = renderer.upload_mesh(MeshData::new(&axis_vertices, None, RenderPass::Opaque)?)?;

    let mut cube_vertices = Vec::new();
    cube_vertices
        .try_reserve_exact(3 * 36)
        .map_err(|_| allocation_error())?;
    append_diagnostic_cuboid(
        &mut cube_vertices,
        [17.0, 0.0, 34.0],
        [21.0, 5.0, 38.0],
        rgba(220, 175, 70, 255),
    );
    append_diagnostic_cuboid(
        &mut cube_vertices,
        [27.0, 0.0, 35.0],
        [31.0, 8.0, 39.0],
        rgba(178, 96, 65, 255),
    );
    append_diagnostic_cuboid(
        &mut cube_vertices,
        [21.0, 0.0, 42.0],
        [26.0, 3.0, 47.0],
        rgba(112, 145, 197, 255),
    );
    let cubes = renderer.upload_mesh(MeshData::new(&cube_vertices, None, RenderPass::Opaque)?)?;

    let camera = Camera::new(
        62.0,
        480.0 / 272.0,
        0.1,
        128.0,
        [24.0, 16.0, 24.0],
        [24.0, 0.0, 41.0],
        [0.0, 1.0, 0.0],
    )?;
    let mut clock = PspClock;
    let started = clock.now_micros()?;
    psp::dprintln!(
        "RUSTCRAFT_RENDER_DIAGNOSTIC_READY plane_chunks=9 cubes=3 axes=x_red_y_green_z_blue"
    );
    loop {
        renderer.begin_frame(&camera, rgba(119, 171, 221, 255))?;
        for (mesh, transform) in &plane_meshes {
            renderer.draw_mesh(*mesh, transform)?;
        }
        renderer.draw_mesh(axes, &Matrix4::identity())?;
        renderer.draw_mesh(cubes, &Matrix4::identity())?;
        renderer.submit_frame()?;
        if clock.now_micros()?.saturating_sub(started) >= 8_000_000 {
            break;
        }
    }
    psp::dprintln!("RUSTCRAFT_RENDER_DIAGNOSTIC_DONE");
    Ok(())
}

fn diagnostic_chunk_plane(color: u32) -> [RenderVertex; 6] {
    let vertex = |position| RenderVertex::new([0.0, 0.0], color, position);
    [
        vertex([0.0, 0.0, 0.0]),
        vertex([0.0, 0.0, 16.0]),
        vertex([16.0, 0.0, 16.0]),
        vertex([0.0, 0.0, 0.0]),
        vertex([16.0, 0.0, 16.0]),
        vertex([16.0, 0.0, 0.0]),
    ]
}

fn append_diagnostic_cuboid(
    vertices: &mut Vec<RenderVertex>,
    min: [f32; 3],
    max: [f32; 3],
    color: u32,
) {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let faces = [
        [[x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
        [[x1, y0, z0], [x0, y0, z0], [x0, y1, z0], [x1, y1, z0]],
        [[x0, y1, z0], [x0, y1, z1], [x1, y1, z1], [x1, y1, z0]],
        [[x0, y0, z1], [x0, y0, z0], [x1, y0, z0], [x1, y0, z1]],
        [[x1, y0, z1], [x1, y0, z0], [x1, y1, z0], [x1, y1, z1]],
        [[x0, y0, z0], [x0, y0, z1], [x0, y1, z1], [x0, y1, z0]],
    ];
    for [a, b, c, d] in faces {
        for position in [a, b, c, a, c, d] {
            vertices.push(RenderVertex::new([0.0, 0.0], color, position));
        }
    }
}

#[derive(Clone, Copy)]
struct WorldMesh {
    handle: rustcraft_platform_api::MeshHandle,
    chunk: ChunkHandle,
    section_y: u8,
    vertices: usize,
    pass: RenderPass,
    sort_center: [f64; 3],
}

fn section_mesh_center(position: ChunkPos, section_y: u8) -> PlatformResult<[f64; 3]> {
    let origin = position
        .block_origin()
        .map_err(|_| invalid_error(Operation::Render))?;
    Ok([
        f64::from(origin.x) + 8.0,
        f64::from(origin.y) + f64::from(section_y) * 16.0 + 8.0,
        f64::from(origin.z) + 8.0,
    ])
}

fn squared_distance(left: [f64; 3], right: [f64; 3]) -> f64 {
    let dx = left[0] - right[0];
    let dy = left[1] - right[1];
    let dz = left[2] - right[2];
    dx * dx + dy * dy + dz * dz
}

fn draw_world_mesh(
    chunks: &ChunkStore,
    renderer: &mut HardwareRenderer,
    mesh: &WorldMesh,
    render_origin: BlockPos,
) -> PlatformResult<()> {
    let chunk_position = chunks
        .position(mesh.chunk)
        .map_err(|_| invalid_error(Operation::Render))?;
    let chunk_origin = chunk_position
        .block_origin()
        .map_err(|_| invalid_error(Operation::Render))?;
    let transform = Matrix4::translation(
        (i64::from(chunk_origin.x) - i64::from(render_origin.x)) as f32,
        (i64::from(chunk_origin.y + i32::from(mesh.section_y) * 16) - i64::from(render_origin.y))
            as f32,
        (i64::from(chunk_origin.z) - i64::from(render_origin.z)) as f32,
    )?;
    renderer.draw_mesh(mesh.handle, &transform)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DirtyMeshSection {
    chunk: ChunkHandle,
    section_y: u8,
}

struct DirtyMeshQueue {
    sections: [Option<DirtyMeshSection>; RESIDENT_CHUNKS * 16],
    len: usize,
    priority_sections: [Option<DirtyMeshSection>; MAX_EDIT_MESH_PRIORITY_SECTIONS],
    priority_len: usize,
}

struct PendingMeshBuild {
    section: DirtyMeshSection,
    mesh: Option<ChunkMesh>,
    lightmap: MeshLightmapSnapshot,
}

struct PendingStreamMeshBuild {
    center: ChunkPos,
    rebuild_chunks: [ChunkPos; RESIDENT_CHUNKS],
    rebuild_count: usize,
    chunk_index: usize,
    section_y: u8,
    mesh: Option<ChunkMesh>,
    lightmap: MeshLightmapSnapshot,
    staged_meshes: Vec<WorldMesh>,
    timing: MeshBuildTiming,
    work_us: u64,
    preflight_us: u64,
}

struct PendingStreamChunkSave {
    handle: ChunkHandle,
    position: ChunkPos,
    job: RegionWriteJob<i32>,
    timing: StreamChunkSaveTiming,
    elapsed_us: u64,
    accounted_bytes: u64,
}

struct PendingStreamChunkGeneration {
    center: ChunkPos,
    position: ChunkPos,
    handle: ChunkHandle,
    generation: PendingChunkGeneration,
    started_us: u64,
    preparation_us: u64,
    slices: u32,
    slice_total_us: u64,
    max_slice_us: u64,
}

struct CompletedStreamChunkSave {
    position: ChunkPos,
    timing: StreamChunkSaveTiming,
    elapsed_us: u64,
    region_cache_updated: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StreamMeshBuildStep {
    Progress,
    Restarted,
    Complete,
}


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MeshRefreshProgress {
    chunk: ChunkPos,
    section_y: u8,
    layer_end: u8,
    complete: bool,
    restarted: bool,
    priority: bool,
    pending_sections: usize,
}

impl DirtyMeshQueue {
    const fn new() -> Self {
        Self {
            sections: [None; RESIDENT_CHUNKS * 16],
            len: 0,
            priority_sections: [None; MAX_EDIT_MESH_PRIORITY_SECTIONS],
            priority_len: 0,
        }
    }

    fn insert(&mut self, section: DirtyMeshSection) -> PlatformResult<()> {
        if self.sections[..self.len].contains(&Some(section)) {
            return Ok(());
        }
        if self.len == self.sections.len() {
            return Err(allocation_error());
        }
        self.sections[self.len] = Some(section);
        self.len += 1;
        Ok(())
    }

    fn prioritize(&mut self, sections: &[Option<DirtyMeshSection>]) -> PlatformResult<()> {
        if sections.len() > self.priority_sections.len() {
            return Err(allocation_error());
        }
        self.priority_sections.fill(None);
        self.priority_len = 0;
        for section in sections.iter().copied().flatten() {
            let priority = Some(section);
            if self.priority_sections[..self.priority_len].contains(&priority) {
                continue;
            }
            self.priority_sections[self.priority_len] = priority;
            self.priority_len += 1;
        }
        crate::mesh_edit_queue::move_many_to_front(
            &mut self.sections[..self.len],
            &self.priority_sections[..self.priority_len],
        );
        Ok(())
    }

    fn is_priority(&self, section: DirtyMeshSection) -> bool {
        self.priority_sections[..self.priority_len].contains(&Some(section))
    }

    fn clear_priority(&mut self, section: DirtyMeshSection) {
        let Some(index) = self.priority_sections[..self.priority_len]
            .iter()
            .position(|candidate| *candidate == Some(section))
        else {
            return;
        };
        self.priority_sections
            .copy_within(index + 1..self.priority_len, index);
        self.priority_len -= 1;
        self.priority_sections[self.priority_len] = None;
    }

    fn clear(&mut self) {
        self.sections[..self.len].fill(None);
        self.len = 0;
        self.priority_sections.fill(None);
        self.priority_len = 0;
    }

    fn pop_front(&mut self) -> Option<DirtyMeshSection> {
        let section = self.sections.first().copied().flatten()?;
        self.sections.copy_within(1..self.len, 0);
        self.len -= 1;
        self.sections[self.len] = None;
        Some(section)
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    const fn len(&self) -> usize {
        self.len
    }
}

struct InteractiveWorld {
    chunks: ChunkStore,
    chunk_handles: Vec<ChunkHandle>,
    meshes: Vec<WorldMesh>,
    window: ChunkWindow,
    streaming_transition: StreamingTransition,
    stream_precommit_timing: StreamPrecommitTiming,
    region_cache: Option<CachedRegion>,
    generator: Option<LegacyOverworldGenerator>,
    pending_stream_generation: Option<PendingStreamChunkGeneration>,
    generated_seed: Option<i64>,
    generated_paths: Option<LegacyWorldPaths>,
    pending_mesh_build: Option<PendingMeshBuild>,
    pending_stream_mesh_build: Option<PendingStreamMeshBuild>,
    pending_stream_save: Option<PendingStreamChunkSave>,
    pending_light_rebuild: Option<PendingLightRebuild>,
    light_scheduler: DirtyLightScheduler,
    pending_skylight_centers: [Option<ChunkPos>; RESIDENT_CHUNKS],
    failed_light_updates: [Option<FailedLightUpdate>; RESIDENT_CHUNKS],
    lightmap: [u32; 256],
    fluid_ticks: FluidTickQueue,
    simulation_tick: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FailedLightUpdate {
    position: ChunkPos,
    block_revision: u64,
    light_bytes: usize,
    light_sections: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RuntimeLightError {
    Rebuild(ResidentBlockLightError),
    Store(ChunkError),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RuntimeLightReport {
    position: ChunkPos,
    dirty_sections: u16,
    chunks_rebuilt: usize,
    changed_sections: [Option<ChangedLightSections>; 9],
    changed_count: usize,
    skipped_unlit_edit: bool,
    skylight_requested: bool,
    elapsed_us: Option<u64>,
    operations: usize,
    result: Result<(), RuntimeLightError>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct LightMeshQueueStats {
    changed_light_sections: u32,
    dependent_mesh_sections: u32,
    added_mesh_sections: u32,
}

struct PendingLightRebuild {
    job: ResidentBlockLightRebuild,
    position: ChunkPos,
    dirty_sections: u16,
    neighborhood: [ChunkHandle; 9],
    positions: [ChunkPos; 9],
    revisions: [u64; 9],
    light_revisions: [u64; 9],
    captured_dirty: [(ChunkHandle, u16); 9],
    count: usize,
    skylight_center: Option<ChunkPos>,
    target_revision: u64,
    started_at_us: u64,
    operations: usize,
}

struct GeneratedWorldSession {
    startup: rustcraft_save_anvil::WorldStartup,
    paths: LegacyWorldPaths,
    seed: i64,
    world_time: WorldClock,
    world_weather: WorldWeather,
    world_random: JavaRandom,
    created: bool,
    player: Option<LegacyPlayerSaveState>,
}

#[derive(Clone, Copy, Debug)]
enum StreamFailure {
    RegionFile(PlatformError),
    Lighting(PlatformError),
    Import(ChunkImportError),
    FluidQueue(PlatformError),
    Generation(TerrainGenerationError),
    ProtectedChunk(ChunkError),
    ChunkSave(PlatformError),
    MeshUpload(PlatformError),
    MeshRollback {
        upload: PlatformError,
        restore: PlatformError,
    },
    ChunkEviction(PlatformError),
    EvictionRollback {
        eviction: PlatformError,
        restore: PlatformError,
    },
}

#[derive(Clone, Copy, Debug)]
struct MeshUploadMeasurement {
    advance_us: u64,
    precommit_us: u64,
    chunk_save_us: u64,
    precommit_light_wait_frames: u32,
    preflight_us: u64,
    elapsed_us: u64,
    release_us: u64,
    geometry_build_us: u64,
    vertex_convert_us: u64,
    renderer_upload_us: u64,
    eviction_us: u64,
    mesh_count: usize,
    vertex_count: usize,
    rebuilt_chunk_count: usize,
    reused_mesh_count: usize,
    #[cfg(feature = "mesh-profile")]
    profile: MeshBuildProfile,
}

#[derive(Clone, Copy, Debug, Default)]
struct StreamPrecommitTiming {
    center: Option<ChunkPos>,
    elapsed_us: u64,
    save_us: u64,
    light_wait_frames: u32,
}

#[derive(Clone, Copy, Debug, Default)]
struct StreamChunkSaveTiming {
    lighting_us: u64,
    chunk_build_us: u64,
    region_cache_setup_us: u64,
    region_plan_us: u64,
    region_plan_validation_us: u64,
    region_plan_parse_us: u64,
    region_plan_nbt_encode_us: u64,
    region_plan_compression_us: u64,
    region_plan_sector_plan_us: u64,
    transaction_setup_us: u64,
    synchronous_preparation_us: u64,
    region_commit_us: u64,
}

impl Default for MeshUploadMeasurement {
    fn default() -> Self {
        Self {
            advance_us: 0,
            precommit_us: 0,
            chunk_save_us: 0,
            precommit_light_wait_frames: 0,
            preflight_us: 0,
            elapsed_us: 0,
            release_us: 0,
            geometry_build_us: 0,
            vertex_convert_us: 0,
            renderer_upload_us: 0,
            eviction_us: 0,
            mesh_count: 0,
            vertex_count: 0,
            rebuilt_chunk_count: 0,
            reused_mesh_count: 0,
            #[cfg(feature = "mesh-profile")]
            profile: MeshBuildProfile::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct MeshBuildTiming {
    geometry_build_us: u64,
    vertex_convert_us: u64,
    renderer_upload_us: u64,
    #[cfg(feature = "mesh-profile")]
    profile: MeshBuildProfile,
}

#[derive(Clone, Copy)]
struct MeshWindowContext<'a> {
    window: ChunkWindow,
    center: ChunkPos,
    lightmap: &'a [u32; 256],
}

#[derive(Clone, Copy, Debug)]
enum StreamChunkSource {
    Anvil,
    Generated,
}

#[derive(Clone, Copy, Debug)]
enum StreamEvent {
    Loaded {
        position: ChunkPos,
        source: StreamChunkSource,
    },
    Committed {
        center: ChunkPos,
        upload: MeshUploadMeasurement,
    },
    Failed(ChunkPos, StreamFailure),
}

struct StreamProgress {
    transitioning: bool,
    event: Option<StreamEvent>,
}

impl InteractiveWorld {
    fn block_light_at_or_adjacent_to_edit(&self, edited: BlockPos) -> PlatformResult<bool> {
        const OFFSETS: [(i32, i32, i32); 7] = [
            (0, 0, 0),
            (-1, 0, 0),
            (1, 0, 0),
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
        ];
        for (dx, dy, dz) in OFFSETS {
            let Ok(position) = edited.offset_checked(dx, dy, dz) else {
                continue;
            };
            match self.chunks.light_at(position, LightChannel::Block) {
                Ok(value) if value != 0 => return Ok(true),
                Ok(_) | Err(ChunkError::BlockOutOfBounds | ChunkError::ChunkNotResident) => {}
                Err(error) => return Err(chunk_error(error)),
            }
        }
        Ok(false)
    }

    fn build_saved(
        storage: &mut PspStorage,
        heap: &mut HeapAccounting,
        log: &mut SessionLog,
    ) -> PlatformResult<(Self, DVec3)> {
        let center = ChunkPos::new(-24, -21);
        let window =
            ChunkWindow::new(CHUNK_WINDOW_RADIUS).map_err(|_| invalid_error(Operation::Memory))?;
        let region_position = center.region_and_local().0;
        let region_bytes = read_region_file(storage, region_position, heap)?;
        log.line(
            storage,
            format_args!(
                "startup,stage=region_loaded,x={},z={},bytes={}",
                region_position.x,
                region_position.z,
                region_bytes.len()
            ),
        );
        log.flush(storage);
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(
                RESIDENT_CHUNKS,
                RESIDENT_CHUNKS * 16,
                RESIDENT_CHUNKS * 16 * 8192,
                RESIDENT_CHUNKS,
            )
            .with_light_budget(RESIDENT_LIGHT_SECTIONS, RESIDENT_LIGHT_BYTES),
        )
        .map_err(chunk_error)?;
        let mut chunk_handles = Vec::new();
        chunk_handles
            .try_reserve_exact(RESIDENT_CHUNKS)
            .map_err(|_| allocation_error())?;
        let mut fluid_ticks = FluidTickQueue::new().map_err(fluid_queue_error)?;
        log.line(storage, "startup,stage=chunk_store_ready");
        log.flush(storage);
        let window_radius = i32::from(CHUNK_WINDOW_RADIUS);
        for z_offset in -window_radius..=window_radius {
            for x_offset in -window_radius..=window_radius {
                let position = ChunkPos::new(center.x + x_offset, center.z + z_offset);
                log.line(
                    storage,
                    format_args!(
                        "startup,stage=chunk_import_begin,x={},z={}",
                        position.x, position.z
                    ),
                );
                log.flush(storage);
                if !region_contains_chunk(&region_bytes, position)? {
                    log.line(
                        storage,
                        format_args!(
                            "startup,stage=chunk_missing,x={},z={},source=anvil",
                            position.x, position.z
                        ),
                    );
                    continue;
                }
                let report = import_region_chunk(&region_bytes, position, &mut chunks)
                    .map_err(|_| invalid_error(Operation::Read))?;
                schedule_loaded_fluid_ticks(&mut fluid_ticks, &report.fluid_ticks, 0)?;
                chunks
                    .advance_lifecycle(report.handle, ChunkLifecycle::MeshPending)
                    .map_err(chunk_error)?;
                chunks
                    .advance_lifecycle(report.handle, ChunkLifecycle::Ready)
                    .map_err(chunk_error)?;
                chunk_handles.push(report.handle);
                log.line(
                    storage,
                    format_args!(
                        "startup,stage=chunk_ready,x={},z={},sections={}",
                        position.x, position.z, report.section_count
                    ),
                );
                log.flush(storage);
            }
        }
        let region_cache_bytes =
            u64::try_from(region_bytes.len()).map_err(|_| invalid_error(Operation::Heap))?;
        drop(region_bytes);
        heap.release(region_cache_bytes)?;

        let spawn = find_safe_spawn(&chunks, -384, -336)?;
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(SAVED_WORLD_MESHES)
            .map_err(|_| allocation_error())?;
        Ok((
            Self {
                chunks,
                chunk_handles,
                meshes,
                window,
                streaming_transition: StreamingTransition::new(center),
                stream_precommit_timing: StreamPrecommitTiming::default(),
                region_cache: None,
                generator: None,
                pending_stream_generation: None,
                generated_seed: None,
                generated_paths: None,
                pending_mesh_build: None,
                pending_stream_mesh_build: None,
                pending_stream_save: None,
                pending_light_rebuild: None,
                light_scheduler: DirtyLightScheduler::new(),
                pending_skylight_centers: [None; RESIDENT_CHUNKS],
                failed_light_updates: [None; RESIDENT_CHUNKS],
                lightmap: build_legacy_lightmap(&LightmapInputs::overworld_day()),
                fluid_ticks,
                simulation_tick: 0,
            },
            spawn,
        ))
    }

    fn build_generated(
        session: &GeneratedWorldSession,
        storage: &mut PspStorage,
        heap: &mut HeapAccounting,
        log: &mut SessionLog,
        renderer: &mut HardwareRenderer,
        loading: &mut WorldLoadingScreen,
    ) -> PlatformResult<(Self, DVec3)> {
        let seed = session.seed;
        let paths = session.paths.clone();
        let day_time = session.world_time.day_time();
        let weather = session.world_weather;
        let window =
            ChunkWindow::new(CHUNK_WINDOW_RADIUS).map_err(|_| invalid_error(Operation::Memory))?;
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(
                RESIDENT_CHUNKS,
                RESIDENT_CHUNKS * 16,
                RESIDENT_CHUNKS * 16 * CHUNK_STORE_SECTION_BYTE_BUDGET,
                RESIDENT_CHUNKS,
            )
            .with_light_budget(RESIDENT_LIGHT_SECTIONS, RESIDENT_LIGHT_BYTES),
        )
        .map_err(chunk_error)?;
        let mut chunk_handles = Vec::new();
        chunk_handles
            .try_reserve_exact(RESIDENT_CHUNKS)
            .map_err(|_| allocation_error())?;
        let mut fluid_ticks = FluidTickQueue::new().map_err(fluid_queue_error)?;
        let mut generator =
            LegacyOverworldGenerator::new(seed, LegacyWorldType::Default).map_err(terrain_error)?;
        let mut region_cache = None;
        let mut generated_any_chunk = false;

        loading.present(renderer, "terrain", 0, CHUNK_WINDOW_CHUNKS)?;
        log.line(storage, format_args!("generation,stage=begin,seed={seed}"));
        log.flush(storage);
        let [spawn_x, spawn_y, spawn_z] = session.startup.spawn;
        let [x, _, z] = session.player.map_or(
            [f64::from(spawn_x), f64::from(spawn_y), f64::from(spawn_z)],
            |player| player.motion.position,
        );
        let mut positions = [ChunkPos::new(0, 0); CHUNK_WINDOW_CHUNKS];
        let center = window
            .plan_startup(x, z, &mut positions)
            .map_err(|_| invalid_error(Operation::Read))?;
        log.line(
            storage,
            format_args!(
                "generation,stage=window,center_x={},center_z={},restored={}",
                center.x,
                center.z,
                session.player.is_some()
            ),
        );
        for position in positions {
            log.line(
                storage,
                format_args!(
                    "generation,stage=chunk_begin,seed={seed},x={},z={}",
                    position.x, position.z
                ),
            );
            log.flush(storage);
            let region_position = position.region_and_local().0;
            if paths
                .region_exists(storage, region_position)
                .map_err(|error| world_directory_error(error, Operation::Read))?
            {
                let region_paths = paths
                    .region_paths(region_position)
                    .map_err(|error| world_directory_error(error, Operation::Read))?;
                ensure_region_cached_at(
                    storage,
                    heap,
                    &mut region_cache,
                    region_position,
                    &region_paths,
                )?;
                let region_bytes = &region_cache
                    .as_ref()
                    .ok_or_else(|| invalid_error(Operation::Read))?
                    .bytes();
                if region_contains_chunk(region_bytes, position)? {
                    let report = import_region_chunk(region_bytes, position, &mut chunks)
                        .map_err(|_| invalid_error(Operation::Read))?;
                    schedule_loaded_fluid_ticks(&mut fluid_ticks, &report.fluid_ticks, 0)?;
                    for state in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                        chunks
                            .advance_lifecycle(report.handle, state)
                            .map_err(chunk_error)?;
                    }
                    chunk_handles.push(report.handle);
                    loading.present(
                        renderer,
                        "terrain",
                        chunk_handles.len(),
                        CHUNK_WINDOW_CHUNKS,
                    )?;
                    log.line(
                        storage,
                        format_args!(
                            "generation,stage=chunk_loaded,seed={seed},x={},z={},source=anvil",
                            position.x, position.z
                        ),
                    );
                    log.flush(storage);
                    continue;
                }
            }
            let handle = chunks.request_chunk(position).map_err(chunk_error)?;
            let generation_started = PspClock.now_micros()?;
            let mut pending = match generator.begin_chunk_generation(position) {
                Ok(pending) => pending,
                Err(error) => {
                    let _ = chunks.evict_clean(handle);
                    return Err(terrain_error(error));
                }
            };
            let preparation_us = PspClock.now_micros()?.saturating_sub(generation_started);
            let mut generation_slices = 0_u32;
            let mut max_generation_slice_us = 0_u64;
            let mut total_generation_slice_us = 0_u64;
            loop {
                let slice_started = PspClock.now_micros()?;
                let generation_budget =
                    pending.recommended_work_budget(GENERATED_WORLDGEN_WORK_UNITS_PER_FRAME);
                let complete =
                    match generator.advance_chunk_generation(&mut pending, generation_budget) {
                        Ok(complete) => complete,
                        Err(error) => {
                            let _ = chunks.evict_clean(handle);
                            return Err(terrain_error(error));
                        }
                    };
                let slice_us = PspClock.now_micros()?.saturating_sub(slice_started);
                generation_slices = generation_slices.saturating_add(1);
                max_generation_slice_us = max_generation_slice_us.max(slice_us);
                total_generation_slice_us = total_generation_slice_us.saturating_add(slice_us);
                if complete {
                    break;
                }
            }
            let publish_started = PspClock.now_micros()?;
            if let Err(error) = generator.publish_chunk_generation(&mut chunks, handle, &pending) {
                let _ = chunks.evict_clean(handle);
                return Err(terrain_error(error));
            }
            let publish_us = PspClock.now_micros()?.saturating_sub(publish_started);
            for state in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                chunks
                    .advance_lifecycle(handle, state)
                    .map_err(chunk_error)?;
            }
            let lighting_started = PspClock.now_micros()?;
            rebuild_runtime_skylight_sections(&mut chunks, &[handle], heap)?;
            let lighting_us = PspClock.now_micros()?.saturating_sub(lighting_started);
            generated_any_chunk = true;
            chunk_handles.push(handle);
            loading.present(
                renderer,
                "terrain",
                chunk_handles.len(),
                CHUNK_WINDOW_CHUNKS,
            )?;
            log.line(
                storage,
                format_args!(
                    "generation,stage=chunk_ready,seed={seed},x={},z={},sections={},prepare_us={},slices={},slice_total_us={},max_slice_us={},publish_us={},lighting_us={},elapsed_us={}",
                    position.x,
                    position.z,
                    chunks.section_count(),
                    preparation_us,
                    generation_slices,
                    total_generation_slice_us,
                    max_generation_slice_us,
                    publish_us,
                    lighting_us,
                    PspClock.now_micros()?.saturating_sub(generation_started)
                ),
            );
            log.flush(storage);
        }

        // New in-memory terrain has no Anvil light arrays yet. Start with a
        // direct per-chunk SkyLight rebuild above, then propagate across the
        // loaded spawn neighborhood before its first mesh is constructed.
        // Imported generated-world chunks keep their stored light arrays
        // unless a newly generated chunk requires this local boundary update.
        if generated_any_chunk {
            let spawn_neighborhood = ready_chunk_neighborhood(&chunks, &chunk_handles, center)?;
            rebuild_runtime_skylight_sections(&mut chunks, &spawn_neighborhood, heap)?;
        }

        // The player can resume far from the original world spawn. Never derive
        // level.dat spawn from the terrain under a returning player.
        let spawn = if session.player.is_none() {
            find_safe_spawn(&chunks, spawn_x, spawn_z)?
        } else {
            DVec3::new(
                f64::from(spawn_x) + 0.5,
                f64::from(spawn_y),
                f64::from(spawn_z) + 0.5,
            )
        };
        if cfg!(any(
            feature = "glass-preview",
            feature = "glass-preview-opaque"
        )) {
            let fixture_x = block_coordinate(spawn.x)?;
            let fixture_y = block_coordinate(spawn.y)? + 1;
            let fixture_z = block_coordinate(spawn.z)? + 4;
            for offset_x in 0..2 {
                chunks
                    .set_block(
                        BlockPos::new(fixture_x + offset_x, fixture_y, fixture_z),
                        BlockState::from_raw(20),
                    )
                    .map_err(chunk_error)?;
                chunks
                    .set_block(
                        BlockPos::new(fixture_x + offset_x, fixture_y, fixture_z + 1),
                        STONE,
                    )
                    .map_err(chunk_error)?;
            }
            log.line(
                storage,
                format_args!(
                    "glass_preview,seed={seed},glass_x={fixture_x},glass_y={fixture_y},glass_z={fixture_z},pair=2,opaque_backing=stone"
                ),
            );
            log.flush(storage);
        }
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(SAVED_WORLD_MESHES)
            .map_err(|_| allocation_error())?;
        log.line(
            storage,
            format_args!(
                "generation,stage=ready,seed={seed},chunks={},sections={},spawn_x={:.1},spawn_y={:.1},spawn_z={:.1}",
                chunk_handles.len(),
                chunks.section_count(),
                spawn.x,
                spawn.y,
                spawn.z
            ),
        );
        log.flush(storage);

        Ok((
            Self {
                chunks,
                chunk_handles,
                meshes,
                window,
                streaming_transition: StreamingTransition::new(center),
                stream_precommit_timing: StreamPrecommitTiming::default(),
                region_cache,
                generator: Some(generator),
                pending_stream_generation: None,
                generated_seed: Some(seed),
                generated_paths: Some(paths),
                pending_mesh_build: None,
                pending_stream_mesh_build: None,
                pending_stream_save: None,
                pending_light_rebuild: None,
                light_scheduler: DirtyLightScheduler::new(),
                pending_skylight_centers: [None; RESIDENT_CHUNKS],
                failed_light_updates: [None; RESIDENT_CHUNKS],
                lightmap: build_legacy_lightmap(&LightmapInputs::overworld_for_weather(
                    day_time,
                    0.0,
                    weather.previous_rain(),
                    weather.rain(),
                    weather.previous_thunder(),
                    weather.thunder(),
                )),
                fluid_ticks,
                simulation_tick: 0,
            },
            spawn,
        ))
    }

    fn save_generated_chunks(
        &mut self,
        storage: &mut PspStorage,
        heap: &mut HeapAccounting,
        only: Option<ChunkHandle>,
        timing: Option<&mut StreamChunkSaveTiming>,
        defer_stream_commit: bool,
    ) -> PlatformResult<()> {
        if defer_stream_commit && (only.is_none() || self.pending_stream_save.is_some()) {
            return Err(invalid_error(Operation::Write));
        }
        if !defer_stream_commit && self.pending_stream_save.is_some() {
            let Some(_) = self.step_pending_stream_save(storage, heap, usize::MAX)? else {
                return Err(invalid_error(Operation::Write));
            };
        }
        let Some(paths) = self.generated_paths.clone() else {
            return Ok(());
        };

        let mut targets = Vec::new();
        targets
            .try_reserve_exact(self.chunk_handles.len())
            .map_err(|_| allocation_error())?;
        for &handle in &self.chunk_handles {
            let position = self.chunks.position(handle).map_err(chunk_error)?;
            if !self
                .window
                .contains(self.streaming_transition.committed_center(), position)
                || only.is_some_and(|requested| requested != handle)
                || !self.chunks.is_dirty(handle).map_err(chunk_error)?
            {
                continue;
            }
            targets.push(handle);
        }
        if targets.is_empty() {
            return Ok(());
        }

        let mut timing = timing;
        let mut save_clock = PspClock;
        let lighting_started = if timing.is_some() {
            Some(save_clock.now_micros()?)
        } else {
            None
        };
        if let Some(handle) = only {
            if self.pending_light_before_stream_save(handle)? {
                return Err(invalid_error(Operation::Write));
            }
        } else {
            self.finish_pending_light_before_save()?;
        }
        if let (Some(timing), Some(started)) = (timing.as_deref_mut(), lighting_started) {
            timing.lighting_us = timing
                .lighting_us
                .saturating_add(save_clock.now_micros()?.saturating_sub(started));
        }
        for &handle in &self.chunk_handles {
            let position = self.chunks.position(handle).map_err(chunk_error)?;
            if !self
                .window
                .contains(self.streaming_transition.committed_center(), position)
                || only.is_some_and(|requested| requested != handle)
                || !self.chunks.is_dirty(handle).map_err(chunk_error)?
                || targets.contains(&handle)
            {
                continue;
            }
            targets.push(handle);
        }

        let mut opacity_by_block_id = [0_u8; 4096];
        for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
            if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
                *opacity = properties.light_opacity;
            }
        }
        let timestamp_millis = wall_clock_unix_millis()?;
        let timestamp =
            u32::try_from(timestamp_millis / 1_000).map_err(|_| invalid_error(Operation::Clock))?;
        for handle in targets {
            let position = self.chunks.position(handle).map_err(chunk_error)?;
            if self
                .chunks
                .dirty_light_sections(handle)
                .map_err(chunk_error)?
                != 0
            {
                return Err(invalid_error(Operation::Write));
            }
            let region_position = position.region_and_local().0;
            let region_preparation_started = if timing.is_some() {
                Some(save_clock.now_micros()?)
            } else {
                None
            };
            let cached_region_position =
                self.region_cache.as_ref().map(CachedRegion::position);
            let region_paths = if region_cache_hit(cached_region_position, region_position) {
                paths.region_paths(region_position)
            } else {
                paths.ensure_region_file(storage, region_position)
            }
            .map_err(|error| world_directory_error(error, Operation::Write))?;
            ensure_region_cached_at(
                storage,
                heap,
                &mut self.region_cache,
                region_position,
                &region_paths,
            )?;
            let should_compact = RegionFile::parse(
                &self
                    .region_cache
                    .as_ref()
                    .ok_or_else(|| invalid_error(Operation::Write))?
                    .bytes(),
                RegionLimits::DEFAULT,
            )
            .map_err(|_| invalid_error(Operation::Write))?
            .should_compact()
            .map_err(|_| invalid_error(Operation::Write))?;
            if should_compact {
                paths
                    .compact_region_from_snapshot(
                        storage,
                        region_position,
                        &self
                            .region_cache
                            .as_ref()
                            .ok_or_else(|| invalid_error(Operation::Write))?
                            .bytes(),
                        RegionLimits::DEFAULT,
                    )
                    .map_err(|error| world_directory_error(error, Operation::Write))?;
                if let Some(previous) = self.region_cache.take() {
                    let bytes = u64::try_from(previous.bytes().len())
                        .map_err(|_| invalid_error(Operation::Heap))?;
                    drop(previous);
                    heap.release(bytes)?;
                }
                ensure_region_cached_at(
                    storage,
                    heap,
                    &mut self.region_cache,
                    region_position,
                    &region_paths,
                )?;
            }
            if let (Some(timing), Some(started)) =
                (timing.as_deref_mut(), region_preparation_started)
            {
                timing.region_cache_setup_us = timing
                    .region_cache_setup_us
                    .saturating_add(save_clock.now_micros()?.saturating_sub(started));
            }
            let snapshot = self
                .region_cache
                .as_ref()
                .ok_or_else(|| invalid_error(Operation::Write))?
                .bytes();
            let chunk_build_started = if timing.is_some() {
                Some(save_clock.now_micros()?)
            } else {
                None
            };
            let blocks = export_chunk_block_arrays(&self.chunks, handle)
                .map_err(|_| invalid_error(Operation::Write))?;
            let lighting = export_chunk_light_arrays(&self.chunks, handle, &blocks)
                .map_err(|_| invalid_error(Operation::Write))?;
            let height_map = rebuild_legacy_height_map(&blocks, &opacity_by_block_id)
                .map_err(|_| invalid_error(Operation::Write))?;
            let mut height_map_values = Vec::new();
            height_map_values
                .try_reserve_exact(height_map.len())
                .map_err(|_| allocation_error())?;
            height_map_values.extend_from_slice(&height_map);
            let pending_ticks = pending_fluid_ticks_for_chunk(
                &self.fluid_ticks,
                position,
                self.simulation_tick,
            )?;
            let (_, local) = position.region_and_local();
            let record = RegionFile::parse(snapshot, RegionLimits::DEFAULT)
                .and_then(|region| region.chunk(local.x(), local.z()))
                .map_err(|_| invalid_error(Operation::Read))?;
            let document = if let Some(record) = record {
                rewrite_runtime_chunk_with_fluid_ticks(
                    record,
                    blocks,
                    lighting,
                    height_map_values,
                    &pending_ticks,
                    RegionWriteLimits::DEFAULT,
                )
                .map_err(|_| invalid_error(Operation::Write))?
            } else {
                let metadata = LegacyChunkNbtMetadata {
                    last_update: 0,
                    terrain_populated: false,
                    height_map: height_map_values,
                    biomes: self
                        .generator
                        .as_mut()
                        .ok_or_else(|| invalid_error(Operation::Write))?
                        .biome_ids_for_chunk(position.x, position.z)
                        .map_err(terrain_error)?,
                    entities: Vec::new(),
                    tile_entities: Vec::new(),
                    pending_ticks: Some(pending_ticks),
                };
                build_legacy_chunk_nbt(blocks, lighting, metadata, NbtLimits::DEFAULT)
                    .map_err(|_| invalid_error(Operation::Write))?
            };
            if let (Some(timing), Some(started)) = (timing.as_deref_mut(), chunk_build_started) {
                timing.chunk_build_us = timing
                    .chunk_build_us
                    .saturating_add(save_clock.now_micros()?.saturating_sub(started));
            }
            if defer_stream_commit {
                let region_plan_started = if timing.is_some() {
                    Some(save_clock.now_micros()?)
                } else {
                    None
                };
                let plan = {
                    #[cfg(feature = "diagnostic-long-log")]
                    {
                        if let Some(timing) = timing.as_deref_mut() {
                            let mut clock_failed = false;
                            let (plan, stages) = prepare_chunk_write_with_timing(
                                snapshot,
                                region_position,
                                position,
                                &document,
                                timestamp,
                                RegionWriteLimits::DEFAULT,
                                || match save_clock.now_micros() {
                                    Ok(now) => now,
                                    Err(_) => {
                                        clock_failed = true;
                                        0
                                    }
                                },
                            )
                            .map_err(|error| {
                                world_directory_error(
                                    WorldDirectoryError::RegionWrite(error),
                                    Operation::Write,
                                )
                            })?;
                            if clock_failed {
                                return Err(invalid_error(Operation::Clock));
                            }
                            timing.region_plan_validation_us = timing
                                .region_plan_validation_us
                                .saturating_add(stages.validation_us);
                            timing.region_plan_parse_us = timing
                                .region_plan_parse_us
                                .saturating_add(stages.region_parse_us);
                            timing.region_plan_nbt_encode_us = timing
                                .region_plan_nbt_encode_us
                                .saturating_add(stages.nbt_encode_us);
                            timing.region_plan_compression_us = timing
                                .region_plan_compression_us
                                .saturating_add(stages.compression_us);
                            timing.region_plan_sector_plan_us = timing
                                .region_plan_sector_plan_us
                                .saturating_add(stages.sector_plan_us);
                            plan
                        } else {
                            prepare_chunk_write(
                                snapshot,
                                region_position,
                                position,
                                &document,
                                timestamp,
                                RegionWriteLimits::DEFAULT,
                            )
                            .map_err(|error| {
                                world_directory_error(
                                    WorldDirectoryError::RegionWrite(error),
                                    Operation::Write,
                                )
                            })?
                        }
                    }

                    #[cfg(not(feature = "diagnostic-long-log"))]
                    {
                        prepare_chunk_write(
                            snapshot,
                            region_position,
                            position,
                            &document,
                            timestamp,
                            RegionWriteLimits::DEFAULT,
                        )
                        .map_err(|error| {
                            world_directory_error(
                                WorldDirectoryError::RegionWrite(error),
                                Operation::Write,
                            )
                        })?
                    }
                };
                if let (Some(timing), Some(started)) =
                    (timing.as_deref_mut(), region_plan_started)
                {
                    timing.region_plan_us = timing
                        .region_plan_us
                        .saturating_add(save_clock.now_micros()?.saturating_sub(started));
                }
                let transaction_setup_started = if timing.is_some() {
                    Some(save_clock.now_micros()?)
                } else {
                    None
                };
                let job = RegionWriteJob::<i32>::new(
                    region_paths.file(),
                    region_paths.journal(),
                    region_paths.journal_temp(),
                    snapshot,
                    plan,
                    RegionLimits::DEFAULT,
                )
                .map_err(|error| {
                    world_directory_error(WorldDirectoryError::Transaction(error), Operation::Write)
                })?;
                let accounted_bytes = u64::try_from(job.memory_bytes())
                    .map_err(|_| invalid_error(Operation::Heap))?;
                heap.reserve(accounted_bytes)?;
                if let Err(error) = self
                    .chunks
                    .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
                {
                    heap.release(accounted_bytes)?;
                    return Err(chunk_error(error));
                }
                if let Err(error) = self
                    .chunks
                    .advance_lifecycle(handle, ChunkLifecycle::Saving)
                {
                    heap.release(accounted_bytes)?;
                    return Err(chunk_error(error));
                }
                if let (Some(timing), Some(started)) =
                    (timing.as_deref_mut(), transaction_setup_started)
                {
                    timing.transaction_setup_us = timing
                        .transaction_setup_us
                        .saturating_add(save_clock.now_micros()?.saturating_sub(started));
                }
                self.pending_stream_save = Some(PendingStreamChunkSave {
                    handle,
                    position,
                    job,
                    timing: timing.as_deref().copied().unwrap_or_default(),
                    elapsed_us: 0,
                    accounted_bytes,
                });
                return Ok(());
            }
            self.chunks
                .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
                .map_err(chunk_error)?;
            self.chunks
                .advance_lifecycle(handle, ChunkLifecycle::Saving)
                .map_err(chunk_error)?;
            let region_commit_started = if timing.is_some() {
                Some(save_clock.now_micros()?)
            } else {
                None
            };
            let save_result = paths.save_chunk_document_from_snapshot(
                storage,
                position,
                &document,
                timestamp,
                snapshot,
                RegionWriteLimits::DEFAULT,
            );
            if let (Some(timing), Some(started)) =
                (timing.as_deref_mut(), region_commit_started)
            {
                timing.region_commit_us = timing
                    .region_commit_us
                    .saturating_add(save_clock.now_micros()?.saturating_sub(started));
            }
            if let Some(previous) = self.region_cache.take() {
                let bytes = u64::try_from(previous.bytes().len())
                    .map_err(|_| invalid_error(Operation::Heap))?;
                drop(previous);
                heap.release(bytes)?;
            }
            match save_result {
                Ok(()) => self
                    .chunks
                    .mark_saved_after_commit(handle)
                    .map_err(chunk_error)?,
                Err(error) => {
                    self.chunks
                        .finish_save_failure(handle)
                        .map_err(chunk_error)?;
                    return Err(world_directory_error(error, Operation::Write));
                }
            }
        }
        Ok(())
    }

    fn step_pending_stream_save(
        &mut self,
        storage: &mut PspStorage,
        heap: &mut HeapAccounting,
        append_budget: usize,
    ) -> PlatformResult<Option<CompletedStreamChunkSave>> {
        let Some(pending) = self.pending_stream_save.as_mut() else {
            return Ok(None);
        };
        let mut clock = PspClock;
        let started = clock.now_micros()?;
        let result = pending.job.step(storage, append_budget);
        let elapsed = clock.now_micros()?.saturating_sub(started);
        let complete = match result {
            Ok(complete) => complete,
            Err(error) => {
                let pending = self
                    .pending_stream_save
                    .take()
                    .ok_or_else(|| invalid_error(Operation::Memory))?;
                let lifecycle = self.chunks.finish_save_failure(pending.handle);
                heap.release(pending.accounted_bytes)?;
                if let Some(previous) = self.region_cache.take() {
                    let bytes = u64::try_from(previous.bytes().len())
                        .map_err(|_| invalid_error(Operation::Heap))?;
                    drop(previous);
                    heap.release(bytes)?;
                }
                lifecycle.map_err(chunk_error)?;
                return Err(world_directory_error(
                    WorldDirectoryError::Transaction(error),
                    Operation::Write,
                ));
            }
        };
        if let Some(pending) = self.pending_stream_save.as_mut() {
            pending.elapsed_us = pending.elapsed_us.saturating_add(elapsed);
            pending.timing.region_commit_us =
                pending.timing.region_commit_us.saturating_add(elapsed);
        }
        if !complete {
            return Ok(None);
        }

        let pending = self
            .pending_stream_save
            .take()
            .ok_or_else(|| invalid_error(Operation::Memory))?;
        let region_position = pending.position.region_and_local().0;
        let append_bytes = u64::try_from(pending.job.append_bytes_len())
            .map_err(|_| invalid_error(Operation::Heap))?;
        let mut region_cache_updated = false;
        if let Some(cache) = self.region_cache.as_mut()
            && cache.position() == region_position
            && heap.reserve(append_bytes).is_ok()
        {
            match pending
                .job
                .apply_completed_to_snapshot(cache.bytes_mut())
            {
                Ok(()) => region_cache_updated = true,
                Err(_) => heap.release(append_bytes)?,
            }
        }
        if !region_cache_updated
            && let Some(previous) = self.region_cache.take()
        {
            let bytes = u64::try_from(previous.bytes().len())
                .map_err(|_| invalid_error(Operation::Heap))?;
            drop(previous);
            heap.release(bytes)?;
        }
        let lifecycle = self.chunks.mark_saved_after_commit(pending.handle);
        heap.release(pending.accounted_bytes)?;
        lifecycle.map_err(chunk_error)?;
        Ok(Some(CompletedStreamChunkSave {
            position: pending.position,
            timing: pending.timing,
            elapsed_us: pending.elapsed_us,
            region_cache_updated,
        }))
    }

    fn finish_pending_light_before_save(&mut self) -> PlatformResult<()> {
        for _ in 0..RESIDENT_CHUNKS {
            let mut pending = self.has_pending_skylight();
            for &handle in &self.chunk_handles {
                let position = self.chunks.position(handle).map_err(chunk_error)?;
                if self
                    .window
                    .contains(self.streaming_transition.committed_center(), position)
                    && self
                        .chunks
                        .dirty_light_sections(handle)
                        .map_err(chunk_error)?
                        != 0
                {
                    pending = true;
                    break;
                }
            }
            if !pending {
                return Ok(());
            }

            let Some(report) = self.rebuild_one_dirty_light_chunk(true, false, usize::MAX, 0)
            else {
                continue;
            };
            if report.result.is_err() {
                return Err(invalid_error(Operation::Write));
            }
        }

        for &handle in &self.chunk_handles {
            let position = self.chunks.position(handle).map_err(chunk_error)?;
            if self
                .window
                .contains(self.streaming_transition.committed_center(), position)
                && self
                    .chunks
                    .dirty_light_sections(handle)
                    .map_err(chunk_error)?
                    != 0
            {
                return Err(invalid_error(Operation::Write));
            }
        }
        if self.has_pending_skylight() {
            return Err(invalid_error(Operation::Write));
        }
        Ok(())
    }

    fn pending_light_before_stream_save(&mut self, outgoing: ChunkHandle) -> PlatformResult<bool> {
        let outgoing_position = self.chunks.position(outgoing).map_err(chunk_error)?;
        let active_job = self.pending_light_rebuild.as_ref();
        let mut pending = active_job
            .is_some_and(|job| job.neighborhood[..job.count].contains(&outgoing));
        for center in self.pending_skylight_centers.iter().flatten().copied() {
            if center.x.abs_diff(outgoing_position.x) > 1
                || center.z.abs_diff(outgoing_position.z) > 1
            {
                continue;
            }
            let in_flight = active_job.is_some_and(|job| job.skylight_center == Some(center));
            let center_ready = self.chunk_handles.iter().any(|&handle| {
                self.chunks.position(handle) == Ok(center)
                    && self.chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
            });
            if !center_ready && !in_flight {
                return Err(invalid_error(Operation::Write));
            }
            pending = true;
        }

        if DirtyLightScheduler::has_ready_dirty_rebuild_covering(
            &self.chunks,
            &self.chunk_handles,
            outgoing,
        ) {
            let light_bytes = self.chunks.light_bytes();
            let light_sections = self.chunks.light_section_count();
            let handle_count = self.chunk_handles.len().min(RESIDENT_CHUNKS);
            for index in 0..handle_count {
                let handle = self.chunk_handles[index];
                let position = self.chunks.position(handle).map_err(chunk_error)?;
                if position.x.abs_diff(outgoing_position.x) > 1
                    || position.z.abs_diff(outgoing_position.z) > 1
                    || self.chunks.lifecycle(handle) != Ok(ChunkLifecycle::Ready)
                {
                    continue;
                }
                let dirty = self.chunks.dirty_light_sections(handle).map_err(chunk_error)?;
                if dirty == 0 {
                    continue;
                }
                let revision = self.chunks.revision(handle).map_err(chunk_error)?;
                if self.light_failure_is_current(position, revision, light_bytes, light_sections) {
                    return Err(invalid_error(Operation::Write));
                }
                pending = true;
            }
        }
        Ok(pending)
    }

    fn build_synthetic() -> PlatformResult<Self> {
        let mut chunks = ChunkStore::new(
            ChunkStoreConfig::new(
                RESIDENT_CHUNKS,
                RESIDENT_CHUNKS * 16,
                2 * 1024 * 1024,
                RESIDENT_CHUNKS,
            )
            .with_light_budget(RESIDENT_LIGHT_SECTIONS, RESIDENT_LIGHT_BYTES),
        )
        .map_err(chunk_error)?;
        let mut chunk_handles = Vec::new();
        chunk_handles
            .try_reserve_exact(RESIDENT_CHUNKS)
            .map_err(|_| allocation_error())?;
        for position in [
            ChunkPos::new(-1, -1),
            ChunkPos::new(0, -1),
            ChunkPos::new(-1, 0),
            ChunkPos::new(0, 0),
        ] {
            chunk_handles.push(chunks.request_chunk(position).map_err(chunk_error)?);
        }

        // A 32×32 platform spanning both negative and positive chunk coordinates.
        for z in -16..16 {
            for x in -16..16 {
                chunks
                    .set_block(BlockPos::new(x, 0, z), STONE)
                    .map_err(chunk_error)?;
            }
        }

        // A broken wall gives a clear target and a walk-through opening.
        for x in -9..=9 {
            if (-1..=1).contains(&x) {
                continue;
            }
            for y in 1..=3 {
                chunks
                    .set_block(BlockPos::new(x, y, 9), STONE)
                    .map_err(chunk_error)?;
            }
        }
        for y in 2..=3 {
            chunks
                .set_block(BlockPos::new(0, y, 6), STONE)
                .map_err(chunk_error)?;
        }

        // Raised platform and a three-step rise sit on either side of the x=0 seam.
        for z in 3..=6 {
            for x in -5..=-2 {
                chunks
                    .set_block(BlockPos::new(x, 1, z), STONE)
                    .map_err(chunk_error)?;
            }
        }
        for (x, height) in [(0, 1), (1, 2), (2, 3)] {
            for y in 1..=height {
                for z in 4..=7 {
                    chunks
                        .set_block(BlockPos::new(x, y, z), STONE)
                        .map_err(chunk_error)?;
                }
            }
        }

        // Low obstacles and a raised cross-chunk bridge exercise grounded movement.
        for (x, z, height) in [(-8, 2, 2), (-6, 4, 3), (7, -4, 2), (11, 1, 3)] {
            for y in 1..=height {
                chunks
                    .set_block(BlockPos::new(x, y, z), STONE)
                    .map_err(chunk_error)?;
            }
        }
        // Four perimeter walls make the test arena's resident boundary visible and solid.
        for y in 1..=4 {
            for step in -16..16 {
                for position in [
                    BlockPos::new(-16, y, step),
                    BlockPos::new(15, y, step),
                    BlockPos::new(step, y, -16),
                    BlockPos::new(step, y, 15),
                ] {
                    chunks.set_block(position, STONE).map_err(chunk_error)?;
                }
            }
        }

        for &handle in &chunk_handles {
            chunks.enqueue_generation(handle).map_err(chunk_error)?;
        }
        for _ in 0..4 {
            let job = chunks
                .take_generation_job()
                .ok_or_else(|| invalid_error(Operation::Memory))?;
            chunks
                .finish_generation_job(job, GenerationOutcome::Succeeded)
                .map_err(chunk_error)?;
            let handle = job.chunk();
            for state in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                chunks
                    .advance_lifecycle(handle, state)
                    .map_err(chunk_error)?;
            }
        }

        Ok(Self {
            chunks,
            chunk_handles,
            meshes: Vec::new(),
            window: ChunkWindow::new(CHUNK_WINDOW_RADIUS)
                .map_err(|_| invalid_error(Operation::Memory))?,
            streaming_transition: StreamingTransition::new(ChunkPos::new(0, 0)),
            stream_precommit_timing: StreamPrecommitTiming::default(),
            region_cache: None,
            generator: None,
            pending_stream_generation: None,
            generated_seed: None,
            generated_paths: None,
            pending_mesh_build: None,
            pending_stream_mesh_build: None,
            pending_stream_save: None,
            pending_light_rebuild: None,
            light_scheduler: DirtyLightScheduler::new(),
            pending_skylight_centers: [None; RESIDENT_CHUNKS],
            failed_light_updates: [None; RESIDENT_CHUNKS],
            lightmap: build_legacy_lightmap(&LightmapInputs::overworld_day()),
            fluid_ticks: FluidTickQueue::new().map_err(fluid_queue_error)?,
            simulation_tick: 0,
        })
    }

    fn upload_meshes(
        &mut self,
        renderer: &mut HardwareRenderer,
        texture: rustcraft_platform_api::TextureHandle,
        loading: Option<&mut WorldLoadingScreen>,
    ) -> PlatformResult<()> {
        clear_world_meshes(&mut self.meshes, renderer)?;
        upload_window_meshes_from_store(
            &self.chunks,
            &self.chunk_handles,
            &mut self.meshes,
            renderer,
            texture,
            MeshWindowContext {
                window: self.window,
                center: self.streaming_transition.committed_center(),
                lightmap: &self.lightmap,
            },
            None,
            loading,
            None,
        )
    }

    fn update_lightmap_for_time(
        &mut self,
        day_time: i64,
        weather: WorldWeather,
        queue: &mut DirtyMeshQueue,
    ) -> PlatformResult<bool> {
        let lightmap = build_legacy_lightmap(&LightmapInputs::overworld_for_weather(
            day_time,
            0.0,
            weather.previous_rain(),
            weather.rain(),
            weather.previous_thunder(),
            weather.thunder(),
        ));
        if lightmap == self.lightmap {
            return Ok(false);
        }

        self.lightmap = lightmap;
        if let Some(pending) = self.pending_mesh_build.as_ref() {
            // Keep the partial mesh alive on its captured lightmap. Requeue its
            // section for the newer table so it can finish first and then be
            // refreshed without starving on the day/night cycle.
            queue.insert(pending.section)?;
        }

        let center = self.streaming_transition.committed_center();
        for mesh in &self.meshes {
            if !self.chunk_handles.contains(&mesh.chunk) {
                continue;
            }
            let position = self.chunks.position(mesh.chunk).map_err(chunk_error)?;
            if self.window.contains(center, position) {
                queue.insert(DirtyMeshSection {
                    chunk: mesh.chunk,
                    section_y: mesh.section_y,
                })?;
            }
        }
        Ok(true)
    }

    fn queue_mesh_sections_for_edit(
        &mut self,
        edited: BlockPos,
        queue: &mut DirtyMeshQueue,
    ) -> PlatformResult<bool> {
        let center = self.streaming_transition.committed_center();
        let edited_chunk = edited.chunk();
        let edited_section_y = u8::try_from(edited.y.div_euclid(16)).ok();
        let mut edited_mesh_section = None;
        let mut affected_sections = [None; MAX_EDIT_MESH_PRIORITY_SECTIONS];
        let mut affected_count = 0;
        for &handle in &self.chunk_handles {
            let position = self.chunks.position(handle).map_err(chunk_error)?;
            if !self.window.contains(center, position) {
                continue;
            }
            for section_y in 0..16 {
                if section_may_depend_on_block_edit(edited, position, section_y) {
                    let section = DirtyMeshSection {
                        chunk: handle,
                        section_y,
                    };
                    if position == edited_chunk && edited_section_y == Some(section_y) {
                        edited_mesh_section = Some(section);
                    }
                    if affected_count == affected_sections.len() {
                        return Err(allocation_error());
                    }
                    affected_sections[affected_count] = Some(section);
                    affected_count += 1;
                    if self
                        .pending_mesh_build
                        .as_ref()
                        .is_none_or(|pending| pending.section != section)
                    {
                        queue.insert(section)?;
                    }
                }
            }
        }

        // Do not let a background lightmap rebuild keep an unrelated partial
        // mesh ahead of a gameplay edit. Requeue its section behind the edit's
        // dependency set; the partial vertex buffer is intentionally dropped
        // because retaining it would require a second in-flight mesh slot.
        let mut preempted_pending_mesh = false;
        if affected_count > 0
            && let Some(pending_section) = self
                .pending_mesh_build
                .as_ref()
                .map(|pending| pending.section)
            && pending_mesh_should_yield_to_edit(
                pending_section,
                &affected_sections[..affected_count],
            )
        {
            self.pending_mesh_build = None;
            queue.insert(pending_section)?;
            preempted_pending_mesh = true;
        }

        if let Some(edited_section) = edited_mesh_section {
            let pending_is_stale = self
                .pending_mesh_build
                .as_ref()
                .filter(|pending| pending.section != edited_section)
                .and_then(|pending| pending.mesh.as_ref())
                .is_some_and(|mesh| mesh.is_stale(&self.chunks));
            if pending_is_stale {
                let stale_pending = self
                    .pending_mesh_build
                    .take()
                    .ok_or_else(|| invalid_error(Operation::Render))?;
                queue.insert(stale_pending.section)?;
            }
            crate::mesh_edit_queue::move_to_front(
                &mut affected_sections[..affected_count],
                Some(edited_section),
            );
        }
        queue.prioritize(&affected_sections[..affected_count])?;
        Ok(preempted_pending_mesh)
    }

    fn queue_mesh_sections_for_light_changes(
        &self,
        changed_sections: &[Option<ChangedLightSections>; 9],
        changed_count: usize,
        queue: &mut DirtyMeshQueue,
    ) -> PlatformResult<LightMeshQueueStats> {
        let mut stats = LightMeshQueueStats::default();
        let center = self.streaming_transition.committed_center();
        for changed in changed_sections.iter().take(changed_count).flatten() {
            let position = self.chunks.position(changed.chunk).map_err(chunk_error)?;
            if !self.window.contains(center, position) {
                continue;
            }
            stats.changed_light_sections = stats
                .changed_light_sections
                .saturating_add(changed.section_mask.count_ones());
            let handle = changed.chunk;
            let mesh_sections = mesh_sections_affected_by_light_changes(changed.section_mask);
            for section_y in 0..16 {
                if mesh_sections & (1 << section_y) == 0 {
                    continue;
                }
                if self
                    .chunks
                    .section_storage_kind(handle, section_y)
                    .map_err(chunk_error)?
                    .is_some()
                {
                    stats.dependent_mesh_sections =
                        stats.dependent_mesh_sections.saturating_add(1);
                    let previous_len = queue.len();
                    queue.insert(DirtyMeshSection {
                        chunk: handle,
                        section_y,
                    })?;
                    stats.added_mesh_sections = stats
                        .added_mesh_sections
                        .saturating_add(queue.len().saturating_sub(previous_len) as u32);
                }
            }
        }
        Ok(stats)
    }

    fn refresh_dirty_mesh_sections(
        &mut self,
        renderer: &mut HardwareRenderer,
        texture: rustcraft_platform_api::TextureHandle,
        dirty: &mut DirtyMeshQueue,
        clock: &mut impl Clock,
    ) -> PlatformResult<Option<MeshRefreshProgress>> {
        let center = self.streaming_transition.committed_center();
        if self.pending_mesh_build.is_none() {
            let Some(section) = dirty.pop_front() else {
                return Ok(None);
            };
            self.pending_mesh_build = Some(PendingMeshBuild {
                section,
                mesh: None,
                lightmap: MeshLightmapSnapshot::capture(&self.lightmap),
            });
        }

        let section = self
            .pending_mesh_build
            .as_ref()
            .ok_or_else(|| invalid_error(Operation::Render))?
            .section;
        if !self.chunk_handles.contains(&section.chunk) {
            self.pending_mesh_build = None;
            dirty.clear_priority(section);
            return Ok(None);
        }
        let position = self.chunks.position(section.chunk).map_err(chunk_error)?;
        if !self.window.contains(center, position) {
            self.pending_mesh_build = None;
            dirty.clear_priority(section);
            return Ok(None);
        }
        let priority = dirty.is_priority(section);

        let has_section_storage = self
            .chunks
            .section_storage_kind(section.chunk, section.section_y)
            .map_err(chunk_error)?
            .is_some();
        let (section_mesh, layer_end, restarted) = if has_section_storage {
            let stale = self
                .pending_mesh_build
                .as_ref()
                .and_then(|pending| pending.mesh.as_ref())
                .is_some_and(|mesh| mesh.is_stale(&self.chunks));
            if stale {
                self.pending_mesh_build
                    .as_mut()
                    .ok_or_else(|| invalid_error(Operation::Render))?
                    .mesh = None;
            }

            let mut start_y = self
                .pending_mesh_build
                .as_ref()
                .and_then(|pending| pending.mesh.as_ref())
                .map(ChunkMesh::next_local_y)
                .unwrap_or(0);
            let priority_started = dirty
                .is_priority(section)
                .then(|| clock.now_micros())
                .transpose()?;
            let mut slices_completed = 0_u8;
            let mut section_mesh = None;
            loop {
                let end_y = start_y.saturating_add(EDIT_MESH_Y_LAYERS_PER_FRAME).min(16);
                let mesh_lightmap = self
                    .pending_mesh_build
                    .as_ref()
                    .ok_or_else(|| invalid_error(Operation::Render))?
                    .lightmap
                    .pixels();
                let part = ChunkMesh::build_in_window_y_range_with_lightmap(
                    &self.chunks,
                    section.chunk,
                    section.section_y,
                    CHUNK_MESH_VERTEX_BUDGET,
                    ChunkMeshYRange::new(start_y, end_y),
                    (self.window, center),
                    mesh_lightmap,
                )
                .map_err(mesh_error)?;

                let pending = self
                    .pending_mesh_build
                    .as_mut()
                    .ok_or_else(|| invalid_error(Operation::Render))?;
                if let Some(mesh) = pending.mesh.as_mut() {
                    if let Err(error) = mesh.append_slice(part, CHUNK_MESH_VERTEX_BUDGET) {
                        if error == ChunkMeshError::SourceChanged {
                            pending.mesh = None;
                            return Ok(Some(MeshRefreshProgress {
                                chunk: position,
                                section_y: section.section_y,
                                layer_end: 0,
                                complete: false,
                                restarted: true,
                                priority,
                                pending_sections: dirty.len().saturating_add(1),
                            }));
                        }
                        return Err(mesh_error(error));
                    }
                } else {
                    pending.mesh = Some(part);
                }
                let mesh = pending
                    .mesh
                    .as_ref()
                    .ok_or_else(|| invalid_error(Operation::Render))?;
                start_y = mesh.next_local_y();
                slices_completed = slices_completed.saturating_add(1);
                if mesh.is_complete() {
                    section_mesh = pending.mesh.take();
                    break;
                }

                let may_batch = if let Some(started) = priority_started {
                    let elapsed = clock.now_micros()?.saturating_sub(started);
                    crate::mesh_edit_queue::continue_priority_mesh_batch(
                        true,
                        elapsed,
                        slices_completed,
                        16,
                        EDIT_MESH_PRIORITY_BUDGET_MICROS,
                    )
                } else {
                    false
                };
                if !may_batch {
                    break;
                }
            }
            (section_mesh, start_y, stale)
        } else {
            (None, 16, false)
        };

        let complete = !has_section_storage || section_mesh.is_some();
        if !complete {
            return Ok(Some(MeshRefreshProgress {
                chunk: position,
                section_y: section.section_y,
                layer_end,
                complete: false,
                restarted,
                priority,
                pending_sections: dirty.len().saturating_add(1),
            }));
        }
        self.pending_mesh_build = None;

        let old_count = self
            .meshes
            .iter()
            .filter(|mesh| mesh.chunk == section.chunk && mesh.section_y == section.section_y)
            .count();
        let new_count = section_mesh
            .as_ref()
            .map(section_mesh_batch_count)
            .unwrap_or(0);
        if self.meshes.len() - old_count + new_count > SAVED_WORLD_MESHES {
            return Err(allocation_error());
        }

        let sort_center = section_mesh_center(position, section.section_y)?;
        let mut replacements = Vec::new();
        replacements
            .try_reserve_exact(new_count)
            .map_err(|_| allocation_error())?;
        let upload_result = (|| {
            if let Some(mesh) = section_mesh.as_ref() {
                for (source_vertices, pass) in [
                    (mesh.vertices(), RenderPass::Opaque),
                    (mesh.cutout_vertices(), RenderPass::Cutout),
                    (mesh.translucent_vertices(), RenderPass::Translucent),
                ] {
                    for source_batch in source_vertices.chunks(RENDER_MESH_VERTEX_BUDGET) {
                        if source_batch.is_empty() {
                            continue;
                        }
                        let mut vertices = Vec::new();
                        vertices
                            .try_reserve_exact(source_batch.len())
                            .map_err(|_| allocation_error())?;
                        vertices.extend(source_batch.iter().map(|vertex| {
                            RenderVertex::new(
                                vertex.texture.atlas_uv(vertex.uv),
                                vertex.color,
                                vertex.position,
                            )
                        }));
                        let vertex_count = vertices.len();
                        let handle = renderer
                            .upload_mesh(MeshData::new(&vertices, Some(texture), pass)?)?;
                        replacements.push(WorldMesh {
                            handle,
                            chunk: section.chunk,
                            section_y: section.section_y,
                            vertices: vertex_count,
                            pass,
                            sort_center,
                        });
                    }
                }
            }
            Ok(())
        })();
        if let Err(error) = upload_result {
            for replacement in replacements {
                renderer.release_mesh(replacement.handle)?;
            }
            return Err(error);
        }

        let mut index = self.meshes.len();
        while index > 0 {
            index -= 1;
            let old = &self.meshes[index];
            if old.chunk == section.chunk && old.section_y == section.section_y {
                renderer.release_mesh(old.handle)?;
                self.meshes.remove(index);
            }
        }
        for replacement in replacements {
            self.meshes.push(replacement);
        }
        dirty.clear_priority(section);

        Ok(Some(MeshRefreshProgress {
            chunk: position,
            section_y: section.section_y,
            layer_end,
            complete: true,
            restarted,
            priority,
            pending_sections: dirty.len(),
        }))
    }

    fn mesh_refresh_pending(&self) -> bool {
        self.pending_mesh_build.is_some()
    }

    fn advance_streaming(
        &mut self,
        storage: &mut PspStorage,
        log: &mut SessionLog,
        heap: &mut HeapAccounting,
        renderer: &mut HardwareRenderer,
        texture: rustcraft_platform_api::TextureHandle,
        player_position: DVec3,
        current_tick: u64,
    ) -> PlatformResult<StreamProgress> {
        #[cfg(not(feature = "diagnostic-long-log"))]
        let _ = log;
        self.simulation_tick = current_tick;
        let player_chunk = player_chunk(player_position)?;
        if self.streaming_transition.target_center().is_none()
            && !self
                .window
                .contains(self.streaming_transition.committed_center(), player_chunk)
        {
            self.streaming_transition.begin(ChunkWindow::next_center(
                self.streaming_transition.committed_center(),
                player_chunk,
            ));
        }
        if self.streaming_transition.target_center().is_none() {
            return Ok(StreamProgress {
                transitioning: false,
                event: None,
            });
        }
        let mut stream_clock = PspClock;
        let mut current = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
        for (output, &handle) in current.iter_mut().zip(&self.chunk_handles) {
            *output = self.chunks.position(handle).map_err(chunk_error)?;
        }
        let mut loads = [ChunkPos::new(0, 0); STREAM_STEP_CHUNKS];
        let mut evictions = [ChunkPos::new(0, 0); STREAM_STEP_CHUNKS];
        let step = self
            .streaming_transition
            .plan_step(
                self.window,
                &current[..self.chunk_handles.len()],
                &mut loads,
                &mut evictions,
                current_tick,
            )
            .map_err(|_| invalid_error(Operation::Memory))?;
        let (center, evict_count, load_position) = match step {
            StreamingStep::Idle => {
                return Ok(StreamProgress {
                    transitioning: false,
                    event: None,
                });
            }
            StreamingStep::Waiting { .. } => {
                return Ok(StreamProgress {
                    transitioning: true,
                    event: None,
                });
            }
            StreamingStep::LoadChunk {
                center,
                position,
                evict_count,
            } => (center, evict_count, Some(position)),
            StreamingStep::ReadyToCommit {
                center,
                evict_count,
            } => (center, evict_count, None),
        };

        if self.stream_precommit_timing.center != Some(center) {
            self.stream_precommit_timing = StreamPrecommitTiming {
                center: Some(center),
                ..StreamPrecommitTiming::default()
            };
        }

        if let Some(position) = load_position {
            #[cfg(feature = "diagnostic-long-log")]
            {
                log.line(
                    storage,
                    format_args!(
                        "stream,load_begin,center_x={},center_z={},x={},z={}",
                        center.x, center.z, position.x, position.z
                    ),
                );
                log.flush(storage);
            }
            if self.generator.is_some() && self.generated_paths.is_some() {
                let pending_matches = self.pending_stream_generation.as_ref().is_some_and(
                    |pending| {
                        pending.center == center
                            && pending.position == position
                            && self.chunks.position(pending.handle).ok() == Some(position)
                    },
                );
                if !pending_matches
                    && let Some(stale) = self.pending_stream_generation.take()
                    && self.chunks.position(stale.handle).ok() == Some(stale.position)
                {
                    let _ = self.chunks.evict_clean(stale.handle);
                }

                if self.pending_stream_generation.is_none() {
                    let paths = self
                        .generated_paths
                        .as_ref()
                        .ok_or_else(|| invalid_error(Operation::Open))?;
                    let anvil_available = streaming_anvil_chunk_available(
                        &mut self.region_cache,
                        paths,
                        storage,
                        heap,
                        position,
                    );
                    match anvil_available {
                        Ok(true) => {}
                        Ok(false) => {
                            let handle = match self.chunks.request_chunk(position) {
                                Ok(handle) => handle,
                                Err(error) => {
                                    let failure = StreamFailure::ProtectedChunk(error);
                                    self.streaming_transition.fail(position, current_tick);
                                    return Ok(StreamProgress {
                                        transitioning: true,
                                        event: Some(StreamEvent::Failed(position, failure)),
                                    });
                                }
                            };
                            let generation_started = stream_clock.now_micros()?;
                            let generation = match self
                                .generator
                                .as_mut()
                                .ok_or_else(|| invalid_error(Operation::Open))?
                                .begin_chunk_generation(position)
                            {
                                Ok(generation) => generation,
                                Err(error) => {
                                    let _ = self.chunks.evict_clean(handle);
                                    let failure = StreamFailure::Generation(error);
                                    self.streaming_transition.fail(position, current_tick);
                                    return Ok(StreamProgress {
                                        transitioning: true,
                                        event: Some(StreamEvent::Failed(position, failure)),
                                    });
                                }
                            };
                            let preparation_us = stream_clock
                                .now_micros()?
                                .saturating_sub(generation_started);
                            self.pending_stream_generation = Some(PendingStreamChunkGeneration {
                                center,
                                position,
                                handle,
                                generation,
                                started_us: generation_started,
                                preparation_us,
                                slices: 0,
                                slice_total_us: 0,
                                max_slice_us: 0,
                            });
                        }
                        Err(failure) => {
                            self.streaming_transition.fail(position, current_tick);
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: Some(StreamEvent::Failed(position, failure)),
                            });
                        }
                    }
                }

                if let Some(pending) = self.pending_stream_generation.as_mut() {
                    let slice_started = stream_clock.now_micros()?;
                    let generation_budget = pending
                        .generation
                        .recommended_work_budget(GENERATED_WORLDGEN_WORK_UNITS_PER_FRAME);
                    let complete = self
                        .generator
                        .as_ref()
                        .ok_or_else(|| invalid_error(Operation::Open))?
                        .advance_chunk_generation(
                            &mut pending.generation,
                            generation_budget,
                        );
                    let slice_us = stream_clock
                        .now_micros()?
                        .saturating_sub(slice_started);
                    pending.slices = pending.slices.saturating_add(1);
                    pending.slice_total_us = pending.slice_total_us.saturating_add(slice_us);
                    pending.max_slice_us = pending.max_slice_us.max(slice_us);
                    match complete {
                        Ok(false) => {
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: None,
                            });
                        }
                        Ok(true) => {}
                        Err(error) => {
                            let failed = self
                                .pending_stream_generation
                                .take()
                                .ok_or_else(|| invalid_error(Operation::Memory))?;
                            let _ = self.chunks.evict_clean(failed.handle);
                            let failure = StreamFailure::Generation(error);
                            self.streaming_transition.fail(position, current_tick);
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: Some(StreamEvent::Failed(position, failure)),
                            });
                        }
                    }

                    let finished = self
                        .pending_stream_generation
                        .take()
                        .ok_or_else(|| invalid_error(Operation::Memory))?;
                    let elapsed_us = stream_clock
                        .now_micros()?
                        .saturating_sub(finished.started_us);
                    let mut loaded_source = None;
                    let load = {
                        let transition = &mut self.streaming_transition;
                        let chunks = &mut self.chunks;
                        let chunk_handles = &mut self.chunk_handles;
                        let generator = self
                            .generator
                            .as_ref()
                            .ok_or_else(|| invalid_error(Operation::Open))?;
                        transition.execute_load(center, position, current_tick, || {
                            let source = complete_streaming_generated_chunk(
                                chunks,
                                chunk_handles,
                                generator,
                                heap,
                                finished.handle,
                                position,
                                &finished.generation,
                            )?;
                            loaded_source = Some(source);
                            Ok(())
                        })
                    };
                    match load {
                        Ok(true) => {
                            log.line(
                                storage,
                                format_args!(
                                    "generation,stage=stream_chunk_ready,x={},z={},prepare_us={},slices={},slice_total_us={},max_slice_us={},elapsed_us={elapsed_us}",
                                    position.x,
                                    position.z,
                                    finished.preparation_us,
                                    finished.slices,
                                    finished.slice_total_us,
                                    finished.max_slice_us
                                ),
                            );
                            log.flush(storage);
                            let source = loaded_source
                                .ok_or_else(|| invalid_error(Operation::Memory))?;
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: Some(StreamEvent::Loaded { position, source }),
                            });
                        }
                        Ok(false) => {
                            self.pending_stream_generation = Some(finished);
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: None,
                            });
                        }
                        Err(error) => {
                            self.chunk_handles
                                .retain(|&handle| handle != finished.handle);
                            if self.chunks.position(finished.handle).ok() == Some(position) {
                                let _ = self.chunks.evict_clean(finished.handle);
                            }
                            return Ok(StreamProgress {
                                transitioning: true,
                                event: Some(StreamEvent::Failed(position, error)),
                            });
                        }
                    }
                }
            }
            let mut loaded_source = None;
            let load = {
                let transition = &mut self.streaming_transition;
                let chunks = &mut self.chunks;
                let chunk_handles = &mut self.chunk_handles;
                let region_cache = &mut self.region_cache;
                let generator = &mut self.generator;
                let generated_paths = self.generated_paths.as_ref();
                let fluid_ticks = &mut self.fluid_ticks;
                transition.execute_load(center, position, current_tick, || {
                    let source = load_streaming_chunk(
                        chunks,
                        chunk_handles,
                        region_cache,
                        generator,
                        generated_paths,
                        fluid_ticks,
                        current_tick,
                        (storage, heap),
                        position,
                    )?;
                    loaded_source = Some(source);
                    Ok(())
                })
            };
            match load {
                Ok(true) => {
                    let source = loaded_source.ok_or_else(|| invalid_error(Operation::Memory))?;
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: Some(StreamEvent::Loaded { position, source }),
                    });
                }
                Ok(false) => return Err(invalid_error(Operation::Read)),
                Err(error) => {
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: Some(StreamEvent::Failed(position, error)),
                    });
                }
            }
        }

        let precommit_started = stream_clock.now_micros()?;
        let mut chunk_save_us = 0_u64;
        let mut saved_outgoing_chunk = false;
        while let Some(index) = self
            .streaming_transition
            .next_precommit_index(center, evict_count)
        {
            let position = evictions[index];
            let Some(&handle) = self
                .chunk_handles
                .iter()
                .find(|&&handle| self.chunks.position(handle).ok() == Some(position))
            else {
                return Err(invalid_error(Operation::Memory));
            };
            if self.chunks.is_dirty(handle).map_err(chunk_error)? {
                let save_already_pending = self
                    .pending_stream_save
                    .as_ref()
                    .is_some_and(|pending| pending.handle == handle);
                if self.pending_stream_save.is_some() && !save_already_pending {
                    return Err(invalid_error(Operation::Write));
                }
                if !save_already_pending
                    && self.generator.is_some()
                    && self.pending_light_before_stream_save(handle)?
                {
                    let elapsed = stream_clock
                        .now_micros()?
                        .saturating_sub(precommit_started);
                    self.stream_precommit_timing.elapsed_us = self
                        .stream_precommit_timing
                        .elapsed_us
                        .saturating_add(elapsed);
                    self.stream_precommit_timing.light_wait_frames = self
                        .stream_precommit_timing
                        .light_wait_frames
                        .saturating_add(1);
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: None,
                    });
                }
                let save_started = stream_clock.now_micros()?;
                let mut save_timing = StreamChunkSaveTiming::default();
                let result = if save_already_pending {
                    Ok(())
                } else if self.generator.is_some() {
                    self.save_generated_chunks(
                        storage,
                        heap,
                        Some(handle),
                        Some(&mut save_timing),
                        true,
                    )
                        .map_err(StreamFailure::ChunkSave)
                } else {
                    Err(StreamFailure::ProtectedChunk(ChunkError::DirtyChunk))
                };
                let preparation_elapsed_us = stream_clock
                    .now_micros()?
                    .saturating_sub(save_started);
                chunk_save_us = chunk_save_us.saturating_add(preparation_elapsed_us);
                if let Some(pending) = self.pending_stream_save.as_mut() {
                    pending.elapsed_us = pending
                        .elapsed_us
                        .saturating_add(preparation_elapsed_us);
                    if !save_already_pending {
                        pending.timing.synchronous_preparation_us = preparation_elapsed_us;
                    }
                }
                if let Err(failure) = result {
                    let Err(failure) = self.finish_stream_precommit(
                        center,
                        position,
                        current_tick,
                        Err(failure),
                    )? else {
                        return Err(invalid_error(Operation::Memory));
                    };
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: Some(StreamEvent::Failed(position, failure)),
                    });
                }
                let step_started = stream_clock.now_micros()?;
                let completed = match self.step_pending_stream_save(
                    storage,
                    heap,
                    STREAM_REGION_APPEND_BYTES_PER_FRAME,
                ) {
                    Ok(completed) => completed,
                    Err(error) => {
                        let failure = StreamFailure::ChunkSave(error);
                        let Err(failure) = self.finish_stream_precommit(
                            center,
                            position,
                            current_tick,
                            Err(failure),
                        )? else {
                            return Err(invalid_error(Operation::Memory));
                        };
                        return Ok(StreamProgress {
                            transitioning: true,
                            event: Some(StreamEvent::Failed(position, failure)),
                        });
                    }
                };
                let step_elapsed_us = stream_clock
                    .now_micros()?
                    .saturating_sub(step_started);
                chunk_save_us = chunk_save_us.saturating_add(step_elapsed_us);
                let Some(completed) = completed else {
                    if self.pending_stream_save.is_none() {
                        return Err(invalid_error(Operation::Memory));
                    }
                    let elapsed = stream_clock
                        .now_micros()?
                        .saturating_sub(precommit_started);
                    self.stream_precommit_timing.elapsed_us = self
                        .stream_precommit_timing
                        .elapsed_us
                        .saturating_add(elapsed);
                    self.stream_precommit_timing.save_us = self
                        .stream_precommit_timing
                        .save_us
                        .saturating_add(chunk_save_us);
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: None,
                    });
                };
                saved_outgoing_chunk = true;
                #[cfg(feature = "diagnostic-long-log")]
                {
                    log.line(
                        storage,
                        format_args!(
                            "stream,precommit_saved=true,x={},z={},save_us={},lighting_us={},chunk_build_us={},region_cache_setup_us={},region_plan_us={},region_plan_validation_us={},region_plan_parse_us={},region_plan_nbt_encode_us={},region_plan_compression_us={},region_plan_sector_plan_us={},transaction_setup_us={},synchronous_preparation_us={},region_commit_us={},region_cache_updated={}",
                            completed.position.x,
                            completed.position.z,
                            completed.elapsed_us,
                            completed.timing.lighting_us,
                            completed.timing.chunk_build_us,
                            completed.timing.region_cache_setup_us,
                            completed.timing.region_plan_us,
                            completed.timing.region_plan_validation_us,
                            completed.timing.region_plan_parse_us,
                            completed.timing.region_plan_nbt_encode_us,
                            completed.timing.region_plan_compression_us,
                            completed.timing.region_plan_sector_plan_us,
                            completed.timing.transaction_setup_us,
                            completed.timing.synchronous_preparation_us,
                            completed.timing.region_commit_us,
                            completed.region_cache_updated
                        ),
                    );
                    log.flush(storage);
                }
            }
            if self.chunks.is_dirty(handle).map_err(chunk_error)? {
                let result = Err(StreamFailure::ProtectedChunk(ChunkError::DirtyChunk));
                if let Err(error) =
                    self.finish_stream_precommit(center, position, current_tick, result)?
                {
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: Some(StreamEvent::Failed(position, error)),
                    });
                }
            }
            if self.chunks.pin_count(handle).map_err(chunk_error)? != 0 {
                let result = Err(StreamFailure::ProtectedChunk(ChunkError::ChunkPinned));
                if let Err(error) =
                    self.finish_stream_precommit(center, position, current_tick, result)?
                {
                    return Ok(StreamProgress {
                        transitioning: true,
                        event: Some(StreamEvent::Failed(position, error)),
                    });
                }
            }
            if let Err(error) =
                self.finish_stream_precommit(center, position, current_tick, Ok(()))?
            {
                return Ok(StreamProgress {
                    transitioning: true,
                    event: Some(StreamEvent::Failed(position, error)),
                });
            }
            if saved_outgoing_chunk {
                let elapsed = stream_clock
                    .now_micros()?
                    .saturating_sub(precommit_started);
                self.stream_precommit_timing.elapsed_us = self
                    .stream_precommit_timing
                    .elapsed_us
                    .saturating_add(elapsed);
                self.stream_precommit_timing.save_us = self
                    .stream_precommit_timing
                    .save_us
                    .saturating_add(chunk_save_us);
                return Ok(StreamProgress {
                    transitioning: true,
                    event: None,
                });
            }
        }
        let precommit_us = stream_clock
            .now_micros()?
            .saturating_sub(precommit_started);
        self.stream_precommit_timing.elapsed_us = self
            .stream_precommit_timing
            .elapsed_us
            .saturating_add(precommit_us);
        self.stream_precommit_timing.save_us = self
            .stream_precommit_timing
            .save_us
            .saturating_add(chunk_save_us);

        let old_center = self.streaming_transition.committed_center();
        let mut rebuild_chunk_storage = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
        let rebuild_count = self
            .window
            .mesh_rebuild_set(
                old_center,
                center,
                &current[..self.chunk_handles.len()],
                &mut rebuild_chunk_storage,
            )
            .map_err(|_| invalid_error(Operation::Memory))?;
        let rebuild_chunks = &rebuild_chunk_storage[..rebuild_count];
        let blocked_position = evictions[..evict_count]
            .first()
            .copied()
            .unwrap_or(old_center);
        self.advance_stream_mesh_build(
            renderer,
            heap,
            texture,
            center,
            rebuild_chunks,
            &evictions[..evict_count],
            blocked_position,
            current_tick,
        )
    }

    fn discard_pending_stream_meshes(
        &mut self,
        renderer: &mut HardwareRenderer,
    ) -> PlatformResult<()> {
        if let Some(pending) = self.pending_stream_mesh_build.take() {
            for mesh in pending.staged_meshes {
                renderer.release_mesh(mesh.handle)?;
            }
        }
        Ok(())
    }

    fn fail_pending_stream_mesh_build(
        &mut self,
        renderer: &mut HardwareRenderer,
        blocked_position: ChunkPos,
        current_tick: u64,
        failure: StreamFailure,
    ) -> PlatformResult<StreamProgress> {
        self.discard_pending_stream_meshes(renderer)?;
        self.streaming_transition.fail(blocked_position, current_tick);
        Ok(StreamProgress {
            transitioning: true,
            event: Some(StreamEvent::Failed(blocked_position, failure)),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn advance_stream_mesh_build(
        &mut self,
        renderer: &mut HardwareRenderer,
        heap: &mut HeapAccounting,
        texture: rustcraft_platform_api::TextureHandle,
        center: ChunkPos,
        rebuild_chunks: &[ChunkPos],
        evictions: &[ChunkPos],
        blocked_position: ChunkPos,
        current_tick: u64,
    ) -> PlatformResult<StreamProgress> {
        let mut clock = PspClock;
        let preflight_started = clock.now_micros()?;
        let preflight = {
            let transition = &mut self.streaming_transition;
            let chunks = &self.chunks;
            let chunk_handles = &self.chunk_handles;
            let meshes = &self.meshes;
            transition.preflight_meshes(center, || {
                preflight_staged_window_mesh_capacity(
                    chunks,
                    chunk_handles,
                    meshes,
                    self.window,
                    center,
                    rebuild_chunks,
                )
            })
        };
        let preflight_us = clock
            .now_micros()?
            .saturating_sub(preflight_started);
        match preflight {
            Ok(true) => {}
            Ok(false) => return Err(invalid_error(Operation::Memory)),
            Err(error) => {
                return self.fail_pending_stream_mesh_build(
                    renderer,
                    blocked_position,
                    current_tick,
                    StreamFailure::MeshUpload(error),
                );
            }
        }

        let matches_pending = self.pending_stream_mesh_build.as_ref().is_some_and(|pending| {
            pending.center == center
                && pending.rebuild_count == rebuild_chunks.len()
                && pending.rebuild_chunks[..pending.rebuild_count] == *rebuild_chunks
        });
        if !matches_pending {
            self.discard_pending_stream_meshes(renderer)?;
            let mut positions = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
            if rebuild_chunks.len() > positions.len() {
                return Err(invalid_error(Operation::Memory));
            }
            positions[..rebuild_chunks.len()].copy_from_slice(rebuild_chunks);
            let mut staged_meshes = Vec::new();
            if staged_meshes
                .try_reserve_exact(SAVED_WORLD_MESHES)
                .is_err()
            {
                return self.fail_pending_stream_mesh_build(
                    renderer,
                    blocked_position,
                    current_tick,
                    StreamFailure::MeshUpload(allocation_error()),
                );
            }
            self.pending_stream_mesh_build = Some(PendingStreamMeshBuild {
                center,
                rebuild_chunks: positions,
                rebuild_count: rebuild_chunks.len(),
                chunk_index: 0,
                section_y: 0,
                mesh: None,
                lightmap: MeshLightmapSnapshot::capture(&self.lightmap),
                staged_meshes,
                timing: MeshBuildTiming::default(),
                work_us: 0,
                preflight_us: 0,
            });
        }
        let pending = self
            .pending_stream_mesh_build
            .as_mut()
            .ok_or_else(|| invalid_error(Operation::Render))?;
        pending.preflight_us = pending.preflight_us.saturating_add(preflight_us);

        let step = build_next_stream_mesh_slice(
            &self.chunks,
            &self.chunk_handles,
            self.window,
            pending,
            texture,
            renderer,
            heap,
        );
        match step {
            Ok(StreamMeshBuildStep::Progress | StreamMeshBuildStep::Restarted) => {
                return Ok(StreamProgress {
                    transitioning: true,
                    event: None,
                });
            }
            Ok(StreamMeshBuildStep::Complete) => {}
            Err(error) => {
                return self.fail_pending_stream_mesh_build(
                    renderer,
                    blocked_position,
                    current_tick,
                    StreamFailure::MeshUpload(error),
                );
            }
        }

        let pending = self
            .pending_stream_mesh_build
            .take()
            .ok_or_else(|| invalid_error(Operation::Render))?;
        let mut next_meshes = Vec::new();
        if next_meshes
            .try_reserve_exact(SAVED_WORLD_MESHES)
            .is_err()
        {
            self.pending_stream_mesh_build = Some(pending);
            return self.fail_pending_stream_mesh_build(
                renderer,
                blocked_position,
                current_tick,
                StreamFailure::MeshUpload(allocation_error()),
            );
        }
        let mut obsolete_handles = Vec::new();
        if obsolete_handles
            .try_reserve_exact(self.meshes.len())
            .is_err()
        {
            self.pending_stream_mesh_build = Some(pending);
            return self.fail_pending_stream_mesh_build(
                renderer,
                blocked_position,
                current_tick,
                StreamFailure::MeshUpload(allocation_error()),
            );
        }
        let mut reused_mesh_count = 0_usize;
        for mesh in &self.meshes {
            let position = self.chunks.position(mesh.chunk).map_err(chunk_error)?;
            if self.window.contains(center, position) && !rebuild_chunks.contains(&position) {
                next_meshes.push(*mesh);
                reused_mesh_count += 1;
            } else {
                obsolete_handles.push(mesh.handle);
            }
        }
        next_meshes.extend(pending.staged_meshes.iter().copied());

        let mut rollback_meshes = None;
        let mut next_meshes = Some(next_meshes);
        let mut eviction_us = 0_u64;
        let replacement = {
            let transition = &mut self.streaming_transition;
            let chunks = &mut self.chunks;
            let meshes = &mut self.meshes;
            transition.execute_mesh_commit(center, blocked_position, current_tick, |stage| {
                match stage {
                    MeshReplacementStage::Replace => {
                        let Some(replacement) = next_meshes.take() else {
                            return Err(invalid_error(Operation::Memory));
                        };
                        rollback_meshes = Some(core::mem::replace(meshes, replacement));
                        Ok(())
                    }
                    MeshReplacementStage::Commit => {
                        let started = clock.now_micros()?;
                        let result = chunks.evict_clean_many(evictions).map_err(chunk_error);
                        eviction_us = clock.now_micros()?.saturating_sub(started);
                        result
                    }
                    MeshReplacementStage::Restore => {
                        if let Some(previous) = rollback_meshes.take() {
                            *meshes = previous;
                        }
                        for mesh in &pending.staged_meshes {
                            renderer.release_mesh(mesh.handle)?;
                        }
                        Ok(())
                    }
                }
            })
        };

        match replacement {
            Ok(true) => {
                let release_started = clock.now_micros()?;
                for handle in obsolete_handles {
                    renderer.release_mesh(handle)?;
                }
                let release_us = clock.now_micros()?.saturating_sub(release_started);
                let evicted_positions = evictions;
                self.chunk_handles.retain(|&handle| {
                    self.chunks
                        .position(handle)
                        .is_ok_and(|position| !evicted_positions.contains(&position))
                });
                let mut upload = MeshUploadMeasurement::default();
                upload.precommit_us = self.stream_precommit_timing.elapsed_us;
                upload.chunk_save_us = self.stream_precommit_timing.save_us;
                upload.precommit_light_wait_frames =
                    self.stream_precommit_timing.light_wait_frames;
                upload.preflight_us = pending.preflight_us;
                upload.elapsed_us = pending.work_us;
                upload.release_us = release_us;
                upload.geometry_build_us = pending.timing.geometry_build_us;
                upload.vertex_convert_us = pending.timing.vertex_convert_us;
                upload.renderer_upload_us = pending.timing.renderer_upload_us;
                #[cfg(feature = "mesh-profile")]
                {
                    upload.profile = pending.timing.profile;
                }
                upload.eviction_us = eviction_us;
                upload.mesh_count = self.meshes.len();
                upload.vertex_count = self.meshes.iter().map(|mesh| mesh.vertices).sum();
                upload.rebuilt_chunk_count = pending.rebuild_count;
                upload.reused_mesh_count = reused_mesh_count;
                upload.advance_us = self
                    .stream_precommit_timing
                    .elapsed_us
                    .saturating_add(pending.work_us)
                    .saturating_add(pending.preflight_us)
                    .saturating_add(eviction_us)
                    .saturating_add(release_us);
                self.stream_precommit_timing = StreamPrecommitTiming::default();
                Ok(StreamProgress {
                    transitioning: false,
                    event: Some(StreamEvent::Committed { center, upload }),
                })
            }
            Ok(false) => {
                for mesh in &pending.staged_meshes {
                    renderer.release_mesh(mesh.handle)?;
                }
                self.streaming_transition.fail(blocked_position, current_tick);
                Ok(StreamProgress {
                    transitioning: true,
                    event: Some(StreamEvent::Failed(
                        blocked_position,
                        StreamFailure::ChunkEviction(invalid_error(Operation::Memory)),
                    )),
                })
            }
            Err(MeshReplacementError::Replace(upload)) => {
                self.fail_pending_stream_mesh_build(
                    renderer,
                    blocked_position,
                    current_tick,
                    StreamFailure::MeshUpload(upload),
                )
            }
            Err(MeshReplacementError::ReplaceAndRestore { replace, restore }) => {
                self.pending_stream_mesh_build = None;
                self.streaming_transition.fail(blocked_position, current_tick);
                Ok(StreamProgress {
                    transitioning: true,
                    event: Some(StreamEvent::Failed(
                        blocked_position,
                        StreamFailure::MeshRollback {
                            upload: replace,
                            restore,
                        },
                    )),
                })
            }
            Err(MeshReplacementError::Commit(eviction)) => {
                self.pending_stream_mesh_build = None;
                Ok(StreamProgress {
                    transitioning: true,
                    event: Some(StreamEvent::Failed(
                        blocked_position,
                        StreamFailure::ChunkEviction(eviction),
                    )),
                })
            }
            Err(MeshReplacementError::CommitAndRestore { commit, restore }) => {
                self.pending_stream_mesh_build = None;
                Ok(StreamProgress {
                    transitioning: true,
                    event: Some(StreamEvent::Failed(
                        blocked_position,
                        StreamFailure::EvictionRollback {
                            eviction: commit,
                            restore,
                        },
                    )),
                })
            }
        }
    }

    fn commit_block_change_with_fluids(
        &mut self,
        edit: ChunkBlockWrite,
        tick: u64,
        dirty_mesh_sections: &mut DirtyMeshQueue,
    ) -> PlatformResult<Option<bool>> {
        let plan = plan_fluid_change(edit.position, edit.state, tick, true, |position| {
            match self.chunks.block(position) {
                BlockQuery::Loaded(state) => Some(state),
                _ => None,
            }
        })
        .map_err(|_| invalid_error(Operation::Clock))?;
        let mut writes = [ChunkBlockWrite::new(edit.position, edit.state); 8];
        writes[0] = edit;
        let mut write_count = 1;
        for planned in plan.writes() {
            if let Some(existing) = writes[..write_count]
                .iter_mut()
                .find(|write| write.position == planned.position)
            {
                existing.state = planned.state;
            } else {
                writes[write_count] = *planned;
                write_count += 1;
            }
        }
        match commit_fluid_block_batch(
            &mut self.chunks,
            &mut self.fluid_ticks,
            &writes[..write_count],
            plan.ticks(),
        ) {
            Ok(_) => {}
            Err(FluidCommitError::Queue(rustcraft_core::fluids::FluidQueueError::Full)) => {
                return Ok(None);
            }
            Err(error) => return Err(fluid_commit_error(error)),
        }
        for request in plan.ticks() {
            self.mark_fluid_tick_dirty(request.position)?;
        }
        let mut preempted = false;
        for write in &writes[..write_count] {
            preempted |= self.queue_mesh_sections_for_edit(write.position, dirty_mesh_sections)?;
        }
        Ok(Some(preempted))
    }

    fn commit_fluid_tick_changes(
        &mut self,
        consumed: FluidTick,
        initial_writes: &[ChunkBlockWrite],
        tick: u64,
        dirty_mesh_sections: &mut DirtyMeshQueue,
    ) -> PlatformResult<Option<bool>> {
        let mut writes = [
            ChunkBlockWrite::new(BlockPos::new(0, 0, 0), BlockState::from_raw(0));
            MAX_FLUID_TICK_BLOCK_WRITES
        ];
        let mut write_count = 0;
        let mut requests = [
            FluidTickRequest::new(BlockPos::new(0, 0, 0), 0, 0, 0);
            MAX_FLUID_TICK_REQUESTS
        ];
        let mut request_count = 0;
        for initial in initial_writes {
            if let Some(existing) = writes[..write_count]
                .iter_mut()
                .find(|write| write.position == initial.position)
            {
                existing.state = initial.state;
            } else {
                if write_count == writes.len() {
                    return Err(invalid_error(Operation::Memory));
                }
                writes[write_count] = *initial;
                write_count += 1;
            }
        }
        for initial in initial_writes {
            let block_id = initial.state.legacy_id().raw();
            if matches!(block_id, 8 | 10) {
                let due_tick = tick
                    .checked_add(fluid_tick_delay(block_id, false))
                    .ok_or_else(|| invalid_error(Operation::Clock))?;
                if request_count == requests.len() {
                    return Err(invalid_error(Operation::Memory));
                }
                requests[request_count] = FluidTickRequest::new(initial.position, block_id, due_tick, 0);
                request_count += 1;
            }
            let plan = plan_fluid_change(
                initial.position,
                initial.state,
                tick,
                false,
                |position| {
                    if let Some(write) = writes[..write_count]
                        .iter()
                        .rev()
                        .find(|write| write.position == position)
                    {
                        Some(write.state)
                    } else {
                        match self.chunks.block(position) {
                            BlockQuery::Loaded(state) => Some(state),
                            _ => None,
                        }
                    }
                },
            )
            .map_err(|_| invalid_error(Operation::Clock))?;
            for planned in plan.writes() {
                if let Some(existing) = writes[..write_count]
                    .iter_mut()
                    .find(|write| write.position == planned.position)
                {
                    existing.state = planned.state;
                } else {
                    if write_count == writes.len() {
                        return Err(invalid_error(Operation::Memory));
                    }
                    writes[write_count] = *planned;
                    write_count += 1;
                }
            }
            if plan.ticks().len() > requests.len().saturating_sub(request_count) {
                return Err(invalid_error(Operation::Memory));
            }
            requests[request_count..request_count + plan.ticks().len()]
                .copy_from_slice(plan.ticks());
            request_count += plan.ticks().len();
        }

        let mut skylight_changed = [false; MAX_FLUID_TICK_BLOCK_WRITES];
        let mut block_light_changed = false;
        for (index, write) in writes[..write_count].iter().enumerate() {
            let BlockQuery::Loaded(before) = self.chunks.block(write.position) else {
                return Err(invalid_error(Operation::Read));
            };
            let (skylight, block_light) =
                self.fluid_light_change_flags(write.position, before, write.state)?;
            skylight_changed[index] = skylight;
            block_light_changed |= block_light;
        }
        match commit_fluid_tick_batch(
            &mut self.chunks,
            &mut self.fluid_ticks,
            consumed,
            &writes[..write_count],
            &requests[..request_count],
        ) {
            Ok(_) => {}
            Err(FluidCommitError::Queue(rustcraft_core::fluids::FluidQueueError::Full)) => {
                return Ok(None);
            }
            Err(error) => return Err(fluid_commit_error(error)),
        }
        self.mark_fluid_tick_dirty(consumed.position)?;
        for request in &requests[..request_count] {
            self.mark_fluid_tick_dirty(request.position)?;
        }
        for (index, write) in writes[..write_count].iter().enumerate() {
            if skylight_changed[index] {
                self.queue_skylight_rebuild(write.position.chunk())?;
            }
            self.queue_mesh_sections_for_edit(write.position, dirty_mesh_sections)?;
        }
        Ok(Some(block_light_changed))
    }

    fn advance_fluid_tick(
        &mut self,
        tick: u64,
        random: &mut JavaRandom,
        dirty_mesh_sections: &mut DirtyMeshQueue,
    ) -> PlatformResult<bool> {
        self.simulation_tick = tick;
        let Some(event) = self.fluid_ticks.next_due(tick) else { return Ok(false) };
        let BlockQuery::Loaded(state) = self.chunks.block(event.position) else {
            self.fluid_ticks.remove(event);
            return Ok(false);
        };
        if state.legacy_id().raw() != event.block_id {
            if self.fluid_ticks.remove(event) {
                self.mark_fluid_tick_dirty(event.position)?;
            }
            return Ok(false);
        }
        let contact = if event.block_id == 10 {
            match lava_contact(event.position, state, |position| match self.chunks.block(position) {
                BlockQuery::Loaded(state) => Some(state),
                _ => None,
            }) {
                Ok(contact) => contact,
                Err(FlowError::MissingChunk) => {
                    self.defer_fluid_tick(event, tick)?;
                    return Ok(false);
                }
                Err(error) => return Err(fluid_flow_error(error)),
            }
        } else {
            state
        };
        if contact != state {
            let writes = [ChunkBlockWrite::new(event.position, contact)];
            return match self.commit_fluid_tick_changes(event, &writes, tick, dirty_mesh_sections)? {
                Some(block_light_changed) => Ok(block_light_changed),
                None => {
                    self.defer_fluid_tick(event, tick)?;
                    Ok(false)
                }
            };
        }
        let mut next_random = *random;
        let changes = match flow_tick(event.position, false, &mut next_random, |position| {
            match self.chunks.block(position) {
                BlockQuery::Loaded(state) => Some(state),
                _ => None,
            }
        }) {
            Ok(changes) => changes,
            Err(FlowError::MissingChunk) => {
                self.defer_fluid_tick(event, tick)?;
                return Ok(false);
            }
            Err(error) => return Err(fluid_flow_error(error)),
        };
        if changes.writes().is_empty() {
            *random = next_random;
            if self.fluid_ticks.remove(event) {
                self.mark_fluid_tick_dirty(event.position)?;
            }
            return Ok(false);
        }
        match self.commit_fluid_tick_changes(event, changes.writes(), tick, dirty_mesh_sections)? {
            Some(block_light_changed) => {
                *random = next_random;
                Ok(block_light_changed)
            }
            None => {
                self.defer_fluid_tick(event, tick)?;
                Ok(false)
            }
        }
    }

    fn defer_fluid_tick(
        &mut self,
        event: rustcraft_core::fluids::FluidTick,
        tick: u64,
    ) -> PlatformResult<()> {
        let delay = fluid_tick_delay(event.block_id, false).max(1);
        let due = tick
            .checked_add(delay)
            .ok_or_else(|| invalid_error(Operation::Clock))?;
        if self
            .fluid_ticks
            .reschedule(event, due)
            .map_err(fluid_queue_error)?
        {
            self.mark_fluid_tick_dirty(event.position)?;
        }
        Ok(())
    }

    fn mark_fluid_tick_dirty(&mut self, position: BlockPos) -> PlatformResult<()> {
        let chunk_position = position.chunk();
        let Some(handle) = self.chunk_handles.iter().copied().find(|&handle| {
            self.chunks.position(handle).ok() == Some(chunk_position)
        }) else {
            return Ok(());
        };
        self.chunks.mark_dirty(handle).map_err(chunk_error)
    }

    fn fluid_light_change_flags(
        &self,
        position: BlockPos,
        before: BlockState,
        after: BlockState,
    ) -> PlatformResult<(bool, bool)> {
        let before = legacy_152_block_light_properties(before.legacy_id().raw());
        let after = legacy_152_block_light_properties(after.legacy_id().raw());
        let before_opacity = before.map_or(0, |properties| properties.light_opacity);
        let after_opacity = after.map_or(0, |properties| properties.light_opacity);
        let before_emission = before.map_or(0, |properties| properties.light_emission);
        let after_emission = after.map_or(0, |properties| properties.light_emission);
        let skylight_changed = before_opacity != after_opacity;
        let block_light_changed = before_emission != after_emission
            || (skylight_changed && self.block_light_at_or_adjacent_to_edit(position)?);
        Ok((skylight_changed, block_light_changed))
    }

    fn queue_skylight_rebuild(&mut self, center: ChunkPos) -> PlatformResult<()> {
        if self.pending_skylight_centers.contains(&Some(center)) {
            return Ok(());
        }
        let slot = self
            .pending_skylight_centers
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or_else(|| invalid_error(Operation::Memory))?;
        *slot = Some(center);
        Ok(())
    }

    fn pending_skylight_center(&self) -> Option<ChunkPos> {
        self.pending_skylight_centers
            .iter()
            .flatten()
            .copied()
            .find(|center| {
                self.chunk_handles.iter().any(|&handle| {
                    self.chunks.position(handle) == Ok(*center)
                        && self.chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
                })
            })
    }

    fn has_pending_skylight(&self) -> bool {
        self.pending_skylight_centers.iter().any(Option::is_some)
    }

    fn clear_pending_skylight(&mut self, center: ChunkPos) {
        for pending in &mut self.pending_skylight_centers {
            if *pending == Some(center) {
                *pending = None;
            }
        }
    }

    /// Rebuilds one loaded 3×3 neighborhood's light per frame at most.
    /// Opacity edits include the cooperative direct/propagated SkyLight pass.
    /// Failed revisions stay dirty but are not retried until inputs change.
    fn rebuild_one_dirty_light_chunk(
        &mut self,
        force_rebuild: bool,
        skip_if_unlit_edit: bool,
        operation_budget: usize,
        now_us: u64,
    ) -> Option<RuntimeLightReport> {
        let count = self.chunk_handles.len().min(RESIDENT_CHUNKS);
        if count == 0 {
            return None;
        }

        let mut resident_positions = [ChunkPos::new(i32::MIN, i32::MIN); RESIDENT_CHUNKS];
        let mut ready_positions = [ChunkPos::new(i32::MIN, i32::MIN); RESIDENT_CHUNKS];
        for (index, &handle) in self.chunk_handles.iter().take(count).enumerate() {
            if let Ok(position) = self.chunks.position(handle) {
                resident_positions[index] = position;
                if self.chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready) {
                    ready_positions[index] = position;
                }
            }
        }
        for failed in &mut self.failed_light_updates {
            if failed.is_some_and(|entry| {
                !resident_positions[..count].contains(&entry.position)
                    || !ready_positions[..count].contains(&entry.position)
            }) {
                *failed = None;
            }
        }

        let mut canceled_pending_rebuild = false;
        if let Some(pending) = self.pending_light_rebuild.take() {
            if self.light_rebuild_snapshot_is_current(&pending) {
                self.pending_light_rebuild = Some(pending);
                return self.advance_pending_light_rebuild(operation_budget, now_us);
            }
            canceled_pending_rebuild = true;
        }

        let mut first_dirty = None;
        let mut full_rebuild_pending = false;
        for &candidate in self.chunk_handles.iter().take(count) {
            if self.chunks.lifecycle(candidate) != Ok(ChunkLifecycle::Ready) {
                continue;
            }
            let dirty = self.chunks.dirty_light_sections(candidate).ok()?;
            if dirty == u16::MAX {
                full_rebuild_pending = true;
            }
            if dirty != 0 && first_dirty.is_none() {
                first_dirty = Some((candidate, dirty));
            }
        }
        let has_failed_light_work = self.failed_light_updates.iter().any(Option::is_some);
        if !self.has_pending_skylight()
            && can_skip_block_light_rebuild_for_edit(
                skip_if_unlit_edit,
                force_rebuild,
                full_rebuild_pending,
                has_failed_light_work,
            )
        {
            let (handle, dirty_sections) = first_dirty?;
            let position = self.chunks.position(handle).ok()?;
            for &candidate in self.chunk_handles.iter().take(count) {
                if self.chunks.lifecycle(candidate) != Ok(ChunkLifecycle::Ready) {
                    continue;
                }
                let dirty = self.chunks.dirty_light_sections(candidate).ok()?;
                if dirty != 0 {
                    self.chunks
                        .clear_dirty_light_sections(candidate, dirty)
                        .ok()?;
                }
            }
            return Some(RuntimeLightReport {
                position,
                dirty_sections,
                chunks_rebuilt: 0,
                changed_sections: [None; 9],
                changed_count: 0,
                skipped_unlit_edit: true,
                skylight_requested: false,
                elapsed_us: None,
                operations: 0,
                result: Ok(()),
            });
        }

        if canceled_pending_rebuild && operation_budget != usize::MAX {
            return None;
        }

        let skylight_center = self.pending_skylight_center();
        let (handle, dirty_sections) = if let Some(center) = skylight_center {
            let handle = self.chunk_handles.iter().copied().find(|&handle| {
                self.chunks.position(handle) == Ok(center)
                    && self.chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
            })?;
            (handle, self.chunks.dirty_light_sections(handle).ok()?)
        } else {
            self.light_scheduler
                .next_ready_dirty_chunk(&self.chunks, &self.chunk_handles[..count])?
        };
        let position = self.chunks.position(handle).ok()?;
        let block_revision = self.chunks.revision(handle).ok()?;
        let light_bytes = self.chunks.light_bytes();
        let light_sections = self.chunks.light_section_count();
        if self.light_failure_is_current(position, block_revision, light_bytes, light_sections) {
            return None;
        }

        let mut neighborhood = [handle; 9];
        let mut positions = [position; 9];
        let mut revisions = [block_revision; 9];
        let mut light_revisions = [self.chunks.light_revision(handle).ok()?; 9];
        let mut captured_dirty = [(handle, 0_u16); 9];
        let mut neighborhood_count = 0;
        for &candidate in self.chunk_handles.iter().take(count) {
            if self.chunks.lifecycle(candidate) != Ok(ChunkLifecycle::Ready) {
                continue;
            }
            let Ok(candidate_position) = self.chunks.position(candidate) else {
                continue;
            };
            if candidate_position.x.abs_diff(position.x) > 1
                || candidate_position.z.abs_diff(position.z) > 1
            {
                continue;
            }
            if neighborhood_count == neighborhood.len() {
                break;
            }
            let Ok(candidate_dirty) = self.chunks.dirty_light_sections(candidate) else {
                continue;
            };
            neighborhood[neighborhood_count] = candidate;
            positions[neighborhood_count] = candidate_position;
            revisions[neighborhood_count] = self.chunks.revision(candidate).ok()?;
            light_revisions[neighborhood_count] = self.chunks.light_revision(candidate).ok()?;
            captured_dirty[neighborhood_count] = (candidate, candidate_dirty);
            neighborhood_count += 1;
        }
        if neighborhood_count == 0 {
            return None;
        }

        let mut opacity_by_block_id = [0_u8; 4096];
        if skylight_center.is_some() {
            for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
                if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
                    *opacity = properties.light_opacity;
                }
            }
        }
        let rebuild = if skylight_center.is_some() {
            ResidentBlockLightRebuild::new_with_skylight(
                &self.chunks,
                &neighborhood[..neighborhood_count],
                &opacity_by_block_id,
            )
        } else {
            ResidentBlockLightRebuild::new(&self.chunks, &neighborhood[..neighborhood_count])
        };
        let job = match rebuild {
            Ok(job) => job,
            Err(error) => {
                self.remember_light_failure(
                    position,
                    block_revision,
                    self.chunks.light_bytes(),
                    self.chunks.light_section_count(),
                );
                return Some(RuntimeLightReport {
                    position,
                    dirty_sections,
                    chunks_rebuilt: 0,
                    changed_sections: [None; 9],
                    changed_count: 0,
                    skipped_unlit_edit: false,
                    skylight_requested: skylight_center.is_some(),
                    elapsed_us: None,
                    operations: 0,
                    result: Err(RuntimeLightError::Rebuild(error)),
                });
            }
        };
        self.pending_light_rebuild = Some(PendingLightRebuild {
            job,
            position,
            dirty_sections,
            neighborhood,
            positions,
            revisions,
            light_revisions,
            captured_dirty,
            count: neighborhood_count,
            skylight_center,
            target_revision: block_revision,
            started_at_us: now_us,
            operations: 0,
        });
        self.advance_pending_light_rebuild(operation_budget, now_us)
    }

    fn light_rebuild_snapshot_is_current(&self, pending: &PendingLightRebuild) -> bool {
        if pending
            .skylight_center
            .is_some_and(|center| !self.pending_skylight_centers.contains(&Some(center)))
        {
            return false;
        }
        for index in 0..pending.count {
            let handle = pending.neighborhood[index];
            if self.chunks.position(handle) != Ok(pending.positions[index])
                || self.chunks.lifecycle(handle) != Ok(ChunkLifecycle::Ready)
                || self.chunks.revision(handle) != Ok(pending.revisions[index])
                || self.chunks.light_revision(handle) != Ok(pending.light_revisions[index])
                || self.chunks.dirty_light_sections(handle) != Ok(pending.captured_dirty[index].1)
            {
                return false;
            }
        }

        let mut ready_neighbor_count = 0;
        for &handle in &self.chunk_handles {
            if self.chunks.lifecycle(handle) != Ok(ChunkLifecycle::Ready) {
                continue;
            }
            let Ok(position) = self.chunks.position(handle) else {
                return false;
            };
            if position.x.abs_diff(pending.position.x) <= 1
                && position.z.abs_diff(pending.position.z) <= 1
            {
                ready_neighbor_count += 1;
                if !pending.neighborhood[..pending.count].contains(&handle) {
                    return false;
                }
            }
        }
        ready_neighbor_count == pending.count
    }

    fn advance_pending_light_rebuild(
        &mut self,
        operation_budget: usize,
        now_us: u64,
    ) -> Option<RuntimeLightReport> {
        let mut pending = self.pending_light_rebuild.take()?;
        let progress = match pending.job.step(&self.chunks, operation_budget) {
            Ok(progress) => progress,
            Err(ResidentBlockLightError::SourceChanged) => return None,
            Err(error) => {
                let elapsed_us = Some(now_us.saturating_sub(pending.started_at_us));
                let operations = pending.operations;
                let report = RuntimeLightReport {
                    position: pending.position,
                    dirty_sections: pending.dirty_sections,
                    chunks_rebuilt: 0,
                    changed_sections: [None; 9],
                    changed_count: 0,
                    skipped_unlit_edit: false,
                    skylight_requested: pending.skylight_center.is_some(),
                    elapsed_us,
                    operations,
                    result: Err(RuntimeLightError::Rebuild(error)),
                };
                self.remember_light_failure(
                    pending.position,
                    pending.target_revision,
                    self.chunks.light_bytes(),
                    self.chunks.light_section_count(),
                );
                return Some(report);
            }
        };
        pending.operations = pending
            .operations
            .saturating_add(progress.processed_operations);
        if !progress.complete {
            self.pending_light_rebuild = Some(pending);
            return None;
        }

        let elapsed_us = Some(now_us.saturating_sub(pending.started_at_us));
        let operations = pending.operations;
        let position = pending.position;
        let dirty_sections = pending.dirty_sections;
        let neighborhood = pending.neighborhood;
        let captured_dirty = pending.captured_dirty;
        let neighborhood_count = pending.count;
        let skylight_center = pending.skylight_center;
        let mut changed_sections = [None; 9];
        let rebuilt = match pending.job.finish() {
            Ok(rebuilt) => rebuilt,
            Err(error) => {
                let report = RuntimeLightReport {
                    position,
                    dirty_sections,
                    chunks_rebuilt: 0,
                    changed_sections: [None; 9],
                    changed_count: 0,
                    skipped_unlit_edit: false,
                    skylight_requested: skylight_center.is_some(),
                    elapsed_us,
                    operations,
                    result: Err(RuntimeLightError::Rebuild(error)),
                };
                self.remember_light_failure(
                    position,
                    pending.target_revision,
                    self.chunks.light_bytes(),
                    self.chunks.light_section_count(),
                );
                return Some(report);
            }
        };
        let rebuild_result = (|| {
            if rebuilt.len() != neighborhood_count {
                return Err(RuntimeLightError::Rebuild(
                    ResidentBlockLightError::InvalidSectionSet,
                ));
            }
            let update_count = rebuilt.iter().map(|chunk| chunk.sections.len()).sum();
            let mut updates = Vec::new();
            updates.try_reserve_exact(update_count).map_err(|_| {
                RuntimeLightError::Rebuild(ResidentBlockLightError::AllocationFailed)
            })?;
            for chunk in &rebuilt {
                for section in &chunk.sections {
                    updates.push(LightSectionUpdate::new(
                        chunk.handle,
                        section.y,
                        &section.block_light,
                        &section.sky_light,
                    ));
                }
            }
            let changed_count = self
                .chunks
                .replace_section_lights_many_with_changes(&updates, &mut changed_sections)
                .map_err(RuntimeLightError::Store)?;
            for &(captured_handle, captured_mask) in &captured_dirty[..neighborhood_count] {
                if captured_mask != 0 {
                    self.chunks
                        .clear_dirty_light_sections(captured_handle, captured_mask)
                        .map_err(RuntimeLightError::Store)?;
                }
            }
            Ok((rebuilt.len(), changed_count))
        })();

        let chunks_rebuilt = rebuild_result.as_ref().map_or(0, |result| result.0);
        let changed_count = rebuild_result.as_ref().map_or(0, |result| result.1);
        let result = rebuild_result.map(|_| ());
        if result.is_ok()
            && let Some(center) = skylight_center
        {
            self.clear_pending_skylight(center);
        }
        if result.is_err() {
            self.remember_light_failure(
                position,
                pending.target_revision,
                self.chunks.light_bytes(),
                self.chunks.light_section_count(),
            );
        } else {
            for &chunk_handle in &neighborhood[..neighborhood_count] {
                if let Ok(chunk_position) = self.chunks.position(chunk_handle) {
                    self.clear_light_failure(chunk_position);
                }
            }
        }
        Some(RuntimeLightReport {
            position,
            dirty_sections,
            chunks_rebuilt,
            changed_sections,
            changed_count,
            skipped_unlit_edit: false,
            skylight_requested: skylight_center.is_some(),
            elapsed_us,
            operations,
            result,
        })
    }

    fn light_failure_is_current(
        &mut self,
        position: ChunkPos,
        revision: u64,
        light_bytes: usize,
        light_sections: usize,
    ) -> bool {
        for slot in &mut self.failed_light_updates {
            let Some(failure) = *slot else {
                continue;
            };
            if failure.position != position {
                continue;
            }
            if failure.block_revision == revision
                && failure.light_bytes == light_bytes
                && failure.light_sections == light_sections
            {
                return true;
            }
            *slot = None;
        }
        false
    }

    fn remember_light_failure(
        &mut self,
        position: ChunkPos,
        revision: u64,
        light_bytes: usize,
        light_sections: usize,
    ) {
        if let Some(slot) = self
            .failed_light_updates
            .iter_mut()
            .find(|slot| slot.is_some_and(|failure| failure.position == position))
        {
            *slot = Some(FailedLightUpdate {
                position,
                block_revision: revision,
                light_bytes,
                light_sections,
            });
        } else if let Some(slot) = self
            .failed_light_updates
            .iter_mut()
            .find(|slot| slot.is_none())
        {
            *slot = Some(FailedLightUpdate {
                position,
                block_revision: revision,
                light_bytes,
                light_sections,
            });
        }
    }

    fn clear_light_failure(&mut self, position: ChunkPos) {
        for slot in &mut self.failed_light_updates {
            if slot.is_some_and(|failure| failure.position == position) {
                *slot = None;
            }
        }
    }

    fn finish_stream_precommit(
        &mut self,
        center: ChunkPos,
        position: ChunkPos,
        current_tick: u64,
        result: Result<(), StreamFailure>,
    ) -> PlatformResult<Result<(), StreamFailure>> {
        match self
            .streaming_transition
            .finish_precommit(center, position, current_tick, result)
        {
            Ok(true) => Ok(Ok(())),
            Ok(false) => Err(invalid_error(Operation::Memory)),
            Err(error) => Ok(Err(error)),
        }
    }

    fn clear_meshes(&mut self, renderer: &mut HardwareRenderer) -> PlatformResult<()> {
        self.discard_pending_stream_meshes(renderer)?;
        clear_world_meshes(&mut self.meshes, renderer)
    }

    fn vertex_count(&self) -> usize {
        self.meshes.iter().map(|mesh| mesh.vertices).sum()
    }
}

fn clear_world_meshes(
    meshes: &mut Vec<WorldMesh>,
    renderer: &mut HardwareRenderer,
) -> PlatformResult<()> {
    for mesh in meshes.iter() {
        renderer.release_mesh(mesh.handle)?;
    }
    meshes.clear();
    Ok(())
}

fn upload_chunk_mesh_batches(
    mesh: &ChunkMesh,
    chunk: ChunkHandle,
    position: ChunkPos,
    texture: rustcraft_platform_api::TextureHandle,
    meshes: &mut Vec<WorldMesh>,
    renderer: &mut HardwareRenderer,
    heap: &mut HeapAccounting,
    timing: Option<&mut MeshBuildTiming>,
) -> PlatformResult<()> {
    let mut timing = timing;
    let mut timing_clock = PspClock;
    let sort_center = section_mesh_center(position, mesh.section_y())?;
    for (source_vertices, pass) in [
        (mesh.vertices(), RenderPass::Opaque),
        (mesh.cutout_vertices(), RenderPass::Cutout),
        (
            mesh.translucent_vertices(),
            if cfg!(feature = "glass-preview-opaque") {
                RenderPass::Opaque
            } else {
                RenderPass::Translucent
            },
        ),
    ] {
        if source_vertices.is_empty() {
            continue;
        }
        for source_batch in source_vertices.chunks(RENDER_MESH_VERTEX_BUDGET) {
            if meshes.len() >= SAVED_WORLD_MESHES {
                return Err(allocation_error());
            }
            let batch_bytes = source_batch
                .len()
                .checked_mul(core::mem::size_of::<RenderVertex>())
                .and_then(|bytes| u64::try_from(bytes).ok())
                .ok_or_else(|| invalid_error(Operation::Heap))?;
            let reserved_bytes = batch_bytes
                .checked_mul(2)
                .ok_or_else(|| invalid_error(Operation::Heap))?;
            heap.reserve(reserved_bytes)?;
            let upload = (|| {
                let convert_started = if timing.is_some() {
                    Some(timing_clock.now_micros()?)
                } else {
                    None
                };
                let mut vertices = Vec::new();
                vertices
                    .try_reserve_exact(source_batch.len())
                    .map_err(|_| allocation_error())?;
                vertices.extend(source_batch.iter().map(|vertex| {
                    RenderVertex::new(
                        vertex.texture.atlas_uv(vertex.uv),
                        vertex.color,
                        vertex.position,
                    )
                }));
                let vertex_count = vertices.len();
                let data = match MeshData::new(&vertices, Some(texture), pass) {
                    Ok(data) => data,
                    Err(error) => {
                        MESH_FAILURE.record(
                            2,
                            0,
                            position,
                            mesh.section_y(),
                            render_pass_code(pass),
                            vertex_count,
                        );
                        return Err(error);
                    }
                };
                let vertex_convert_us = if let Some(started) = convert_started {
                    timing_clock.now_micros()?.saturating_sub(started)
                } else {
                    0
                };
                let upload_started = if timing.is_some() {
                    Some(timing_clock.now_micros()?)
                } else {
                    None
                };
                let handle = match renderer.upload_mesh(data) {
                    Ok(handle) => handle,
                    Err(error) => {
                        MESH_FAILURE.record(
                            3,
                            error.code,
                            position,
                            mesh.section_y(),
                            render_pass_code(pass),
                            vertex_count,
                        );
                        return Err(error);
                    }
                };
                let renderer_upload_us = if let Some(started) = upload_started {
                    timing_clock.now_micros()?.saturating_sub(started)
                } else {
                    0
                };
                Ok((handle, vertex_count, vertex_convert_us, renderer_upload_us))
            })();
            let (handle, vertex_count, vertex_convert_us, renderer_upload_us) = match upload {
                Ok(uploaded) => {
                    heap.release(batch_bytes)?;
                    uploaded
                }
                Err(error) => {
                    heap.release(reserved_bytes)?;
                    return Err(error);
                }
            };
            if let Some(timing) = timing.as_deref_mut() {
                timing.vertex_convert_us =
                    timing.vertex_convert_us.saturating_add(vertex_convert_us);
                timing.renderer_upload_us =
                    timing.renderer_upload_us.saturating_add(renderer_upload_us);
            }
            meshes.push(WorldMesh {
                handle,
                chunk,
                section_y: mesh.section_y(),
                vertices: vertex_count,
                pass,
                sort_center,
            });
        }
    }
    Ok(())
}

fn build_next_stream_mesh_slice(
    chunks: &ChunkStore,
    chunk_handles: &[ChunkHandle],
    window: ChunkWindow,
    pending: &mut PendingStreamMeshBuild,
    texture: rustcraft_platform_api::TextureHandle,
    renderer: &mut HardwareRenderer,
    heap: &mut HeapAccounting,
) -> PlatformResult<StreamMeshBuildStep> {
    let mut clock = PspClock;
    let started = clock.now_micros()?;
    while pending.chunk_index < pending.rebuild_count {
        let position = pending.rebuild_chunks[pending.chunk_index];
        let Some(&handle) = chunk_handles
            .iter()
            .find(|&&candidate| chunks.position(candidate).ok() == Some(position))
        else {
            return Err(invalid_error(Operation::Memory));
        };
        if pending.section_y >= 16 {
            pending.chunk_index += 1;
            pending.section_y = 0;
            continue;
        }
        if chunks
            .section_storage_kind(handle, pending.section_y)
            .map_err(chunk_error)?
            .is_none()
        {
            pending.section_y += 1;
            continue;
        }

        let slice_limit = heap
            .current_bytes()
            .checked_add(STREAM_MESH_SLICE_TRANSIENT_BUDGET)
            .ok_or_else(|| invalid_error(Operation::Heap))?;
        if slice_limit > heap.limit_bytes() {
            return Err(invalid_error(Operation::Heap));
        }

        let start_y = pending
            .mesh
            .as_ref()
            .map(ChunkMesh::next_local_y)
            .unwrap_or(0);
        let end_y = start_y.saturating_add(1).min(16);
        let geometry_started = clock.now_micros()?;
        #[cfg(feature = "mesh-profile")]
        let mut slice_profile = MeshBuildProfile::default();
        #[cfg(feature = "mesh-profile")]
        let mut profile_clock_failed = false;
        #[cfg(feature = "mesh-profile")]
        let mut profile_clock = || match clock.now_micros() {
            Ok(value) => value,
            Err(_) => {
                profile_clock_failed = true;
                0
            }
        };
        #[cfg(feature = "mesh-profile")]
        {
            slice_profile.timer_call_overhead_us = pending.timing.profile.timer_call_overhead_us;
        }
        #[cfg(feature = "mesh-profile")]
        let mut profiler = MeshBuildProfiler::new(&mut profile_clock, &mut slice_profile);
        let build_result = {
            #[cfg(feature = "mesh-profile")]
            {
                ChunkMesh::build_in_window_y_range_with_lightmap_profiled(
                    chunks,
                    handle,
                    pending.section_y,
                    CHUNK_MESH_VERTEX_BUDGET,
                    MeshBuildProfileScope {
                        local_y_range: ChunkMeshYRange::new(start_y, end_y),
                        visible_window: (window, pending.center),
                    },
                    pending.lightmap.pixels(),
                    &mut profiler,
                )
            }
            #[cfg(not(feature = "mesh-profile"))]
            {
                ChunkMesh::build_in_window_y_range_with_lightmap(
                    chunks,
                    handle,
                    pending.section_y,
                    CHUNK_MESH_VERTEX_BUDGET,
                    ChunkMeshYRange::new(start_y, end_y),
                    (window, pending.center),
                    pending.lightmap.pixels(),
                )
            }
        };
        #[cfg(feature = "mesh-profile")]
        {
            drop(profiler);
            drop(profile_clock);
            if profile_clock_failed {
                return Err(invalid_error(Operation::Clock));
            }
        }
        let part = match build_result {
            Ok(mesh) => mesh,
            Err(error) => {
                MESH_FAILURE.record(
                    1,
                    chunk_mesh_error_code(error),
                    position,
                    pending.section_y,
                    -1,
                    0,
                );
                return Err(mesh_error(error));
            }
        };
        #[cfg(feature = "mesh-profile")]
        pending.timing.profile.merge(slice_profile);
        pending.timing.geometry_build_us = pending
            .timing
            .geometry_build_us
            .saturating_add(clock.now_micros()?.saturating_sub(geometry_started));

        if let Some(mesh) = pending.mesh.as_mut() {
            if let Err(error) = mesh.append_slice(part, CHUNK_MESH_VERTEX_BUDGET) {
                if error != ChunkMeshError::SourceChanged {
                    return Err(mesh_error(error));
                }
                pending.mesh = None;
                for staged in pending.staged_meshes.drain(..) {
                    renderer.release_mesh(staged.handle)?;
                }
                pending.chunk_index = 0;
                pending.section_y = 0;
                pending.work_us = pending
                    .work_us
                    .saturating_add(clock.now_micros()?.saturating_sub(started));
                return Ok(StreamMeshBuildStep::Restarted);
            }
        } else {
            pending.mesh = Some(part);
        }

        let mesh = pending
            .mesh
            .as_ref()
            .ok_or_else(|| invalid_error(Operation::Render))?;
        let complete_section = mesh.is_complete();
        if complete_section {
            let mesh = pending
                .mesh
                .take()
                .ok_or_else(|| invalid_error(Operation::Render))?;
            upload_chunk_mesh_batches(
                &mesh,
                handle,
                position,
                texture,
                &mut pending.staged_meshes,
                renderer,
                heap,
                Some(&mut pending.timing),
            )?;
            pending.section_y += 1;
        }
        pending.work_us = pending
            .work_us
            .saturating_add(clock.now_micros()?.saturating_sub(started));
        return Ok(StreamMeshBuildStep::Progress);
    }
    pending.work_us = pending
        .work_us
        .saturating_add(clock.now_micros()?.saturating_sub(started));
    Ok(StreamMeshBuildStep::Complete)
}

fn upload_window_meshes_from_store(
    chunks: &ChunkStore,
    chunk_handles: &[ChunkHandle],
    meshes: &mut Vec<WorldMesh>,
    renderer: &mut HardwareRenderer,
    texture: rustcraft_platform_api::TextureHandle,
    context: MeshWindowContext<'_>,
    rebuild_chunks: Option<&[ChunkPos]>,
    loading: Option<&mut WorldLoadingScreen>,
    timing: Option<&mut MeshBuildTiming>,
) -> PlatformResult<()> {
    let MeshWindowContext {
        window,
        center,
        lightmap,
    } = context;
    let mut loading = loading;
    let mut timing = timing;
    let mut timing_clock = PspClock;
    let total_sections = chunks.section_count();
    let mut completed_sections = 0;
    for &chunk in chunk_handles {
        let position = chunks.position(chunk).map_err(chunk_error)?;
        if !window.contains(center, position) {
            continue;
        }
        if rebuild_chunks.is_some_and(|chunks| !chunks.contains(&position)) {
            continue;
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(chunk, section_y)
                .map_err(chunk_error)?
                .is_none()
            {
                continue;
            }
            let geometry_started = if timing.is_some() {
                Some(timing_clock.now_micros()?)
            } else {
                None
            };
            let mesh_result = ChunkMesh::build_in_window_with_lightmap(
                chunks,
                chunk,
                section_y,
                CHUNK_MESH_VERTEX_BUDGET,
                window,
                center,
                lightmap,
            );
            if let (Some(timing), Some(started)) =
                (timing.as_deref_mut(), geometry_started)
            {
                timing.geometry_build_us = timing
                    .geometry_build_us
                    .saturating_add(timing_clock.now_micros()?.saturating_sub(started));
            }
            let mesh = match mesh_result {
                Ok(mesh) => mesh,
                Err(error) => {
                    MESH_FAILURE.record(
                        1,
                        chunk_mesh_error_code(error),
                        position,
                        section_y,
                        -1,
                        0,
                    );
                    return Err(mesh_error(error));
                }
            };
            for (source_vertices, pass) in [
                (mesh.vertices(), RenderPass::Opaque),
                (mesh.cutout_vertices(), RenderPass::Cutout),
                (
                    mesh.translucent_vertices(),
                    if cfg!(feature = "glass-preview-opaque") {
                        RenderPass::Opaque
                    } else {
                        RenderPass::Translucent
                    },
                ),
            ] {
                if source_vertices.is_empty() {
                    continue;
                }
                for source_batch in source_vertices.chunks(RENDER_MESH_VERTEX_BUDGET) {
                    if meshes.len() >= SAVED_WORLD_MESHES {
                        return Err(allocation_error());
                    }
                    let convert_started = if timing.is_some() {
                        Some(timing_clock.now_micros()?)
                    } else {
                        None
                    };
                    let mut vertices = Vec::new();
                    vertices
                        .try_reserve_exact(source_batch.len())
                        .map_err(|_| allocation_error())?;
                    vertices.extend(source_batch.iter().map(|vertex| {
                        RenderVertex::new(
                            vertex.texture.atlas_uv(vertex.uv),
                            vertex.color,
                            vertex.position,
                        )
                    }));
                    let vertex_count = vertices.len();
                    let data = match MeshData::new(&vertices, Some(texture), pass) {
                        Ok(data) => data,
                        Err(error) => {
                            MESH_FAILURE.record(
                                2,
                                0,
                                position,
                                section_y,
                                render_pass_code(pass),
                                vertex_count,
                            );
                            return Err(error);
                        }
                    };
                    if let (Some(timing), Some(started)) =
                        (timing.as_deref_mut(), convert_started)
                    {
                        timing.vertex_convert_us = timing
                            .vertex_convert_us
                            .saturating_add(timing_clock.now_micros()?.saturating_sub(started));
                    }
                    let upload_started = if timing.is_some() {
                        Some(timing_clock.now_micros()?)
                    } else {
                        None
                    };
                    let upload_result = renderer.upload_mesh(data);
                    if let (Some(timing), Some(started)) =
                        (timing.as_deref_mut(), upload_started)
                    {
                        timing.renderer_upload_us = timing
                            .renderer_upload_us
                            .saturating_add(timing_clock.now_micros()?.saturating_sub(started));
                    }
                    let handle = match upload_result {
                        Ok(handle) => handle,
                        Err(error) => {
                            MESH_FAILURE.record(
                                3,
                                error.code,
                                position,
                                section_y,
                                render_pass_code(pass),
                                vertex_count,
                            );
                            return Err(error);
                        }
                    };
                    meshes.push(WorldMesh {
                        handle,
                        chunk,
                        section_y,
                        vertices: vertex_count,
                        pass,
                        sort_center: section_mesh_center(position, section_y)?,
                    });
                }
            }
            completed_sections += 1;
            if let Some(screen) = loading.as_deref_mut() {
                if let Err(error) = screen.present(renderer, "meshes", completed_sections, total_sections) {
                    MESH_FAILURE.record(
                        4,
                        error.code,
                        position,
                        section_y,
                        -1,
                        completed_sections,
                    );
                    return Err(error);
                }
            }
        }
    }
    Ok(())
}

fn render_pass_code(pass: RenderPass) -> i32 {
    match pass {
        RenderPass::Opaque => 0,
        RenderPass::Cutout => 1,
        RenderPass::Translucent => 2,
    }
}

fn render_mesh_batch_count(vertex_count: usize) -> usize {
    vertex_count.div_ceil(RENDER_MESH_VERTEX_BUDGET)
}

fn section_mesh_batch_count(mesh: &ChunkMesh) -> usize {
    render_mesh_batch_count(mesh.vertices().len())
        + render_mesh_batch_count(mesh.cutout_vertices().len())
        + render_mesh_batch_count(mesh.translucent_vertices().len())
}

fn upload_window_meshes_timed(
    chunks: &ChunkStore,
    chunk_handles: &[ChunkHandle],
    meshes: &mut Vec<WorldMesh>,
    renderer: &mut HardwareRenderer,
    texture: rustcraft_platform_api::TextureHandle,
    context: MeshWindowContext<'_>,
    rebuild_chunks: &[ChunkPos],
    preflight_us: u64,
    measurement: &mut MeshUploadMeasurement,
) -> PlatformResult<()> {
    let mut clock = PspClock;
    let started = clock.now_micros()?;
    let mut reused_mesh_count = 0;
    let mut release_us = 0;
    let mut stage_timing = MeshBuildTiming::default();
    let result = (|| {
        let MeshWindowContext { window, center, .. } = context;
        let release_started = clock.now_micros()?;
        let mut index = 0;
        while index < meshes.len() {
            let chunk_position = chunks.position(meshes[index].chunk).map_err(chunk_error)?;
            if window.contains(center, chunk_position) && !rebuild_chunks.contains(&chunk_position)
            {
                index += 1;
                continue;
            }
            renderer.release_mesh(meshes[index].handle)?;
            meshes.swap_remove(index);
        }
        release_us = clock
            .now_micros()?
            .saturating_sub(release_started);
        reused_mesh_count = meshes.len();
        upload_window_meshes_from_store(
            chunks,
            chunk_handles,
            meshes,
            renderer,
            texture,
            context,
            Some(rebuild_chunks),
            None,
            Some(&mut stage_timing),
        )?;
        Ok(())
    })();
    let elapsed_us = clock.now_micros()?.saturating_sub(started);
    *measurement = MeshUploadMeasurement {
        advance_us: 0,
        precommit_us: 0,
        chunk_save_us: 0,
        precommit_light_wait_frames: 0,
        preflight_us,
        elapsed_us,
        release_us,
        geometry_build_us: stage_timing.geometry_build_us,
        vertex_convert_us: stage_timing.vertex_convert_us,
        renderer_upload_us: stage_timing.renderer_upload_us,
        eviction_us: 0,
        mesh_count: meshes.len(),
        vertex_count: meshes.iter().map(|mesh| mesh.vertices).sum(),
        rebuilt_chunk_count: rebuild_chunks.len(),
        reused_mesh_count,
        #[cfg(feature = "mesh-profile")]
        profile: stage_timing.profile,
    };
    result
}

fn read_region_file(
    storage: &mut PspStorage,
    position: RegionPos,
    heap: &mut HeapAccounting,
) -> PlatformResult<Vec<u8>> {
    let mut path = String::new();
    path.try_reserve_exact(48).map_err(|_| allocation_error())?;
    write!(
        path,
        "{REGION_DIRECTORY}r.{}.{}.mca",
        position.x, position.z
    )
    .map_err(|_| allocation_error())?;
    let file = storage.open(&path, OpenOptions::READ)?;
    let mut accounted_bytes = 0_u64;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length < 8192 || length > RegionLimits::DEFAULT.max_file_bytes as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        let length = usize::try_from(length).map_err(|_| invalid_error(Operation::Read))?;
        let accounted = u64::try_from(length).map_err(|_| invalid_error(Operation::Heap))?;
        heap.reserve(accounted)?;
        accounted_bytes = accounted;
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(length).is_err() {
            return Err(allocation_error());
        }
        bytes.resize(length, 0);
        read_exact(storage, file, &mut bytes)?;
        Ok(bytes)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(bytes), Ok(())) => Ok(bytes),
        (Err(error), _) => {
            if accounted_bytes != 0 {
                heap.release(accounted_bytes)?;
            }
            Err(error)
        }
        (Ok(_), Err(error)) => {
            if accounted_bytes != 0 {
                heap.release(accounted_bytes)?;
            }
            Err(error)
        }
    }
}

fn read_region_file_at(
    storage: &mut PspStorage,
    path: &str,
    journal_path: &str,
    heap: &mut HeapAccounting,
) -> PlatformResult<Vec<u8>> {
    let file = storage.open(&path, OpenOptions::READ)?;
    let mut accounted_bytes = 0_u64;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length < 8192 || length > RegionLimits::DEFAULT.max_file_bytes as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        let length = usize::try_from(length).map_err(|_| invalid_error(Operation::Read))?;
        let accounted = u64::try_from(length).map_err(|_| invalid_error(Operation::Heap))?;
        heap.reserve(accounted)?;
        accounted_bytes = accounted;
        let mut bytes = Vec::new();
        if bytes.try_reserve_exact(length).is_err() {
            return Err(allocation_error());
        }
        bytes.resize(length, 0);
        read_exact(storage, file, &mut bytes)?;
        Ok(bytes)
    })();
    let close = storage.close(file);
    let mut bytes = match (result, close) {
        (Ok(bytes), Ok(())) => bytes,
        (Err(error), _) => {
            if accounted_bytes != 0 {
                heap.release(accounted_bytes)?;
            }
            return Err(error);
        }
        (Ok(_), Err(error)) => {
            if accounted_bytes != 0 {
                heap.release(accounted_bytes)?;
            }
            return Err(error);
        }
    };

    let recovered = (|| match read_region_snapshot_recovering(
        storage,
        path,
        journal_path,
        &mut bytes,
        RegionLimits::DEFAULT,
    ) {
        Ok(length) => Ok(length),
        Err(rustcraft_save_anvil::TransactionError::SnapshotBufferTooSmall) => {
            let actual_length = region_file_length(storage, path)?;
            if actual_length > RegionLimits::DEFAULT.max_file_bytes as u64 {
                return Err(invalid_error(Operation::Read));
            }
            let actual_length =
                usize::try_from(actual_length).map_err(|_| invalid_error(Operation::Heap))?;
            let additional = actual_length.saturating_sub(bytes.len());
            if additional == 0 {
                return Err(invalid_error(Operation::Read));
            }
            let additional_bytes =
                u64::try_from(additional).map_err(|_| invalid_error(Operation::Heap))?;
            let updated_accounting = accounted_bytes
                .checked_add(additional_bytes)
                .ok_or_else(|| invalid_error(Operation::Heap))?;
            heap.reserve(additional_bytes)?;
            accounted_bytes = updated_accounting;
            bytes
                .try_reserve_exact(additional)
                .map_err(|_| allocation_error())?;
            bytes.resize(actual_length, 0);
            read_region_snapshot_recovering(
                storage,
                path,
                journal_path,
                &mut bytes,
                RegionLimits::DEFAULT,
            )
            .map_err(|_| invalid_error(Operation::Read))
        }
        Err(_) => Err(invalid_error(Operation::Read)),
    })();
    match recovered {
        Ok(length) => {
            if length < bytes.len() {
                let release = u64::try_from(bytes.len() - length)
                    .map_err(|_| invalid_error(Operation::Heap))?;
                heap.release(release)?;
                bytes.truncate(length);
            }
            Ok(bytes)
        }
        Err(error) => {
            if accounted_bytes != 0 {
                heap.release(accounted_bytes)?;
            }
            Err(error)
        }
    }
}

fn region_file_length(storage: &mut PspStorage, path: &str) -> PlatformResult<u64> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = storage.seek(file, 0, SeekFrom::End);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Ok(length), Ok(())) => Ok(length),
    }
}

fn ensure_region_cached(
    storage: &mut PspStorage,
    heap: &mut HeapAccounting,
    cache: &mut Option<CachedRegion>,
    position: RegionPos,
) -> PlatformResult<()> {
    if region_cache_hit(cache.as_ref().map(CachedRegion::position), position) {
        return Ok(());
    }
    if let Some(previous) = cache.take() {
        let bytes =
            u64::try_from(previous.bytes().len()).map_err(|_| invalid_error(Operation::Heap))?;
        drop(previous);
        heap.release(bytes)?;
    }
    let bytes = read_region_file(storage, position, heap)?;
    if let Some(previous) = replace_region_cache(cache, position, bytes) {
        let length =
            u64::try_from(previous.bytes().len()).map_err(|_| invalid_error(Operation::Heap))?;
        drop(previous);
        heap.release(length)?;
    }
    Ok(())
}

fn ensure_region_cached_at(
    storage: &mut PspStorage,
    heap: &mut HeapAccounting,
    cache: &mut Option<CachedRegion>,
    position: RegionPos,
    paths: &LegacyRegionPaths,
) -> PlatformResult<()> {
    if region_cache_hit(cache.as_ref().map(CachedRegion::position), position) {
        return Ok(());
    }
    paths
        .recover_compaction(storage, RegionLimits::DEFAULT)
        .map_err(|error| world_directory_error(error, Operation::Read))?;
    if let Some(previous) = cache.take() {
        let bytes =
            u64::try_from(previous.bytes().len()).map_err(|_| invalid_error(Operation::Heap))?;
        drop(previous);
        heap.release(bytes)?;
    }
    let bytes = read_region_file_at(storage, paths.file(), paths.journal(), heap)?;
    if let Some(previous) = replace_region_cache(cache, position, bytes) {
        let length =
            u64::try_from(previous.bytes().len()).map_err(|_| invalid_error(Operation::Heap))?;
        drop(previous);
        heap.release(length)?;
    }
    Ok(())
}

fn region_contains_chunk(region_bytes: &[u8], position: ChunkPos) -> PlatformResult<bool> {
    let region = RegionFile::parse(region_bytes, RegionLimits::DEFAULT)
        .map_err(|_| invalid_error(Operation::Read))?;
    let (_, local) = position.region_and_local();
    region
        .chunk(local.x(), local.z())
        .map(|record| record.is_some())
        .map_err(|_| invalid_error(Operation::Read))
}

fn sync_heap_usage(
    world: &InteractiveWorld,
    renderer_bytes: u64,
    heap: &mut HeapAccounting,
) -> PlatformResult<()> {
    let region_bytes = world
        .region_cache
        .as_ref()
        .map_or(0, |cache| cache.bytes().len() as u64);
    let pending_mesh_bytes = world
        .pending_mesh_build
        .as_ref()
        .and_then(|pending| pending.mesh.as_ref())
        .map_or(0, |mesh| mesh.memory_bytes() as u64);
    let pending_stream_mesh_bytes = world
        .pending_stream_mesh_build
        .as_ref()
        .and_then(|pending| pending.mesh.as_ref())
        .map_or(0, |mesh| mesh.memory_bytes() as u64);
    let pending_light_bytes = world
        .pending_light_rebuild
        .as_ref()
        .map_or(0, |pending| pending.job.memory_bytes() as u64);
    let pending_stream_save_bytes = world
        .pending_stream_save
        .as_ref()
        .map_or(0, |pending| pending.accounted_bytes);
    let expected = renderer_bytes
        .checked_add(world.chunks.section_bytes() as u64)
        .and_then(|bytes| bytes.checked_add(world.chunks.light_bytes() as u64))
        .and_then(|bytes| bytes.checked_add(region_bytes))
        .and_then(|bytes| bytes.checked_add(pending_mesh_bytes))
        .and_then(|bytes| bytes.checked_add(pending_stream_mesh_bytes))
        .and_then(|bytes| bytes.checked_add(pending_light_bytes))
        .and_then(|bytes| bytes.checked_add(pending_stream_save_bytes))
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let accounted = heap.current_bytes();
    if expected > accounted {
        heap.reserve(expected - accounted)?;
    } else if expected < accounted {
        heap.release(accounted - expected)?;
    }
    Ok(())
}

fn generated_world_data(
    seed: i64,
    spawn: DVec3,
    last_played: i64,
    world_time: LegacyWorldTime,
) -> PlatformResult<LegacyWorldData> {
    Ok(LegacyWorldData {
        seed,
        generator_name: NbtString::from_utf8("default"),
        generator_version: 1,
        generator_options: NbtString::default(),
        game_type: 1,
        map_features: true,
        spawn_x: block_coordinate(spawn.x)?,
        spawn_y: block_coordinate(spawn.y)?,
        spawn_z: block_coordinate(spawn.z)?,
        time: world_time.time,
        day_time: world_time.day_time,
        size_on_disk: 0,
        last_played,
        level_name: NbtString::from_utf8("RustCraft Creative"),
        version: 19133,
        rain_time: world_time.rain_time,
        raining: world_time.raining,
        thunder_time: world_time.thunder_time,
        thundering: world_time.thundering,
        hardcore: false,
        allow_commands: true,
        initialized: true,
        game_rules: Vec::new(),
        player: None,
    })
}

fn legacy_player_motion_state(player: &PlayerController) -> LegacyPlayerMotionState {
    let position = player.feet_position();
    let motion = player.velocity();
    LegacyPlayerMotionState {
        position: [position.x, position.y, position.z],
        motion: [motion.x, motion.y, motion.z],
        rotation: [
            player.yaw_units() as f32 / 256.0,
            player.pitch_units() as f32 / 256.0,
        ],
        on_ground: player.on_ground(),
        // The current Creative controller does not accumulate fall distance.
        fall_distance: 0.0,
    }
}

fn legacy_player_inventory(hotbar: &CreativeHotbar) -> LegacyPlayerInventory {
    let mut slots = [None; HOTBAR_SLOT_COUNT];
    for (slot, stack) in hotbar.slots().iter().enumerate() {
        let Some(stack) = stack else {
            continue;
        };
        let (item_id, damage) = stack.item_kind().legacy_fields();
        slots[slot] = Some(LegacyPlayerItemStack {
            item_id,
            count: stack.count(),
            damage,
        });
    }
    LegacyPlayerInventory {
        slots,
        selected_slot: hotbar.selected_slot(),
    }
}

fn restore_creative_hotbar(inventory: LegacyPlayerInventory) -> PlatformResult<CreativeHotbar> {
    let mut slots = [None; HOTBAR_SLOT_COUNT];
    for (slot, saved_stack) in inventory.slots.into_iter().enumerate() {
        let Some(saved_stack) = saved_stack else {
            continue;
        };
        let item_kind = ItemKind::from_legacy_fields(saved_stack.item_id, saved_stack.damage)
            .ok_or_else(|| invalid_error(Operation::Read))?;
        if item_kind
            .block_state()
            .is_some_and(|state| !CREATIVE_CATALOG.contains(&state))
        {
            return Err(invalid_error(Operation::Read));
        }
        slots[slot] = Some(
            ItemStack::new_kind(item_kind, saved_stack.count)
                .map_err(|_| invalid_error(Operation::Read))?,
        );
    }
    CreativeHotbar::from_slots(slots, inventory.selected_slot)
        .map_err(|_| invalid_error(Operation::Read))
}

fn save_generated_world_metadata(
    storage: &mut PspStorage,
    session: &mut GeneratedWorldSession,
    spawn: DVec3,
    last_played: i64,
) -> PlatformResult<()> {
    session
        .startup
        .save(
            &session.paths,
            storage,
            generated_world_data(
                session.seed,
                spawn,
                last_played,
                LegacyWorldTime {
                    time: session.world_time.time(),
                    day_time: session.world_time.day_time(),
                    rain_time: session.world_weather.rain_time(),
                    raining: session.world_weather.is_raining(),
                    thunder_time: session.world_weather.thunder_time(),
                    thundering: session.world_weather.is_thundering(),
                },
            )?,
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .map_err(|error| world_directory_error(error, Operation::Write))
}

fn save_generated_session(
    storage: &mut PspStorage,
    world: &mut InteractiveWorld,
    heap: &mut HeapAccounting,
    session: &mut GeneratedWorldSession,
    spawn: DVec3,
    player: &PlayerController,
    hotbar: &CreativeHotbar,
    log: &mut SessionLog,
) -> PlatformResult<()> {
    log.line(storage, "save_detail,stage=chunks_begin");
    log.flush(storage);
    if let Err(error) = world.save_generated_chunks(storage, heap, None, None, false) {
        log.line(
            storage,
            format_args!(
                "save_detail,stage=chunks_failed,operation={:?},kind={:?},code={}",
                error.operation, error.kind, error.code
            ),
        );
        log.flush(storage);
        return Err(error);
    }
    log.line(storage, "save_detail,stage=chunks_complete");
    log.flush(storage);

    let last_played = wall_clock_unix_millis()?;
    log.line(storage, "save_detail,stage=player_begin");
    log.flush(storage);
    if let Err(error) = session
        .paths
        .save_player_state(
            storage,
            RUNTIME_PLAYER_NAME,
            LegacyPlayerSaveState {
                motion: legacy_player_motion_state(player),
                inventory: Some(legacy_player_inventory(hotbar)),
            },
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .map_err(|error| world_directory_error(error, Operation::Write))
    {
        log.line(
            storage,
            format_args!(
                "save_detail,stage=player_failed,operation={:?},kind={:?},code={}",
                error.operation, error.kind, error.code
            ),
        );
        log.flush(storage);
        return Err(error);
    }
    log.line(storage, "save_detail,stage=player_complete");
    log.flush(storage);

    log.line(storage, "save_detail,stage=metadata_begin");
    log.flush(storage);
    let result = save_generated_world_metadata(storage, session, spawn, last_played);
    match result {
        Ok(()) => {
            log.line(storage, "save_detail,stage=metadata_complete");
            log.flush(storage);
            Ok(())
        }
        Err(error) => {
            log.line(
                storage,
                format_args!(
                    "save_detail,stage=metadata_failed,operation={:?},kind={:?},code={}",
                    error.operation, error.kind, error.code
                ),
            );
            log.flush(storage);
            Err(error)
        }
    }
}

fn world_directory_error(error: WorldDirectoryError, operation: Operation) -> PlatformError {
    match error {
        WorldDirectoryError::Storage(error) => error,
        _ => invalid_error(operation),
    }
}

fn wall_clock_unix_millis() -> PlatformResult<i64> {
    let mut date = core::mem::MaybeUninit::<psp::sys::ScePspDateTime>::uninit();
    // SAFETY: `date` points to writable storage for the PSP RTC result.
    let result = unsafe { psp::sys::sceRtcGetCurrentClock(date.as_mut_ptr(), 0) };
    if result < 0 {
        return Err(PlatformError::new(
            Operation::Clock,
            ErrorKind::Backend,
            result,
        ));
    }
    // SAFETY: a successful RTC call initializes the full date structure.
    let date = unsafe { date.assume_init() };
    let mut seconds = 0_u64;
    // SAFETY: `date` is a valid PSP date and `seconds` is writable.
    let result = unsafe { psp::sys::sceRtcGetTime64_t(&date, &mut seconds) };
    if result < 0 {
        return Err(PlatformError::new(
            Operation::Clock,
            ErrorKind::Backend,
            result,
        ));
    }
    let millis = seconds
        .checked_mul(1_000)
        .and_then(|value| value.checked_add(u64::from(date.microseconds / 1_000)))
        .ok_or_else(|| invalid_error(Operation::Clock))?;
    i64::try_from(millis).map_err(|_| invalid_error(Operation::Clock))
}

fn player_chunk(position: DVec3) -> PlatformResult<ChunkPos> {
    Ok(BlockPos::new(
        block_coordinate(position.x)?,
        0,
        block_coordinate(position.z)?,
    )
    .chunk())
}

fn block_coordinate(value: f64) -> PlatformResult<i32> {
    let floored = libm::floor(value);
    if !floored.is_finite() || floored < f64::from(i32::MIN) || floored > f64::from(i32::MAX) {
        return Err(invalid_error(Operation::Memory));
    }
    Ok(floored as i32)
}

fn preflight_window_mesh_capacity(
    chunks: &ChunkStore,
    chunk_handles: &[ChunkHandle],
    existing_meshes: &[WorldMesh],
    window: ChunkWindow,
    center: ChunkPos,
    rebuild_chunks: &[ChunkPos],
) -> PlatformResult<()> {
    // Use the per-section worst-case draw-batch limit here. Exact meshes are
    // built once in Replace; execute_mesh_commit restores the old window if
    // a target mesh build or upload fails before eviction.
    let mut mesh_count = 0_usize;
    for mesh in existing_meshes {
        let position = chunks.position(mesh.chunk).map_err(chunk_error)?;
        if window.contains(center, position) && !rebuild_chunks.contains(&position) {
            mesh_count = mesh_count
                .checked_add(1)
                .ok_or_else(allocation_error)?;
        }
    }
    for &chunk in chunk_handles {
        let position = chunks.position(chunk).map_err(chunk_error)?;
        if !window.contains(center, position) || !rebuild_chunks.contains(&position) {
            continue;
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(chunk, section_y)
                .map_err(chunk_error)?
                .is_none()
            {
                continue;
            }
            mesh_count = mesh_count
                .checked_add(WORLD_MESH_BATCHES_PER_SECTION)
                .ok_or_else(allocation_error)?;
            if mesh_count > SAVED_WORLD_MESHES {
                return Err(allocation_error());
            }
        }
    }
    Ok(())
}

fn preflight_staged_window_mesh_capacity(
    chunks: &ChunkStore,
    chunk_handles: &[ChunkHandle],
    existing_meshes: &[WorldMesh],
    window: ChunkWindow,
    center: ChunkPos,
    rebuild_chunks: &[ChunkPos],
) -> PlatformResult<()> {
    preflight_window_mesh_capacity(
        chunks,
        chunk_handles,
        existing_meshes,
        window,
        center,
        rebuild_chunks,
    )?;

    let mut staged_upper_bound = 0_usize;
    for &handle in chunk_handles {
        let position = chunks.position(handle).map_err(chunk_error)?;
        if !window.contains(center, position) || !rebuild_chunks.contains(&position) {
            continue;
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .map_err(chunk_error)?
                .is_some()
            {
                staged_upper_bound = staged_upper_bound
                    .checked_add(WORLD_MESH_BATCHES_PER_SECTION)
                    .ok_or_else(allocation_error)?;
            }
        }
    }
    let peak_mesh_count = existing_meshes
        .len()
        .checked_add(staged_upper_bound)
        .ok_or_else(allocation_error)?;
    if peak_mesh_count > SAVED_WORLD_MESHES {
        return Err(allocation_error());
    }
    Ok(())
}

fn streaming_anvil_chunk_available(
    region_cache: &mut Option<CachedRegion>,
    paths: &LegacyWorldPaths,
    storage: &mut PspStorage,
    heap: &mut HeapAccounting,
    position: ChunkPos,
) -> Result<bool, StreamFailure> {
    let region = position.region_and_local().0;
    if !paths
        .region_exists(storage, region)
        .map_err(|error| StreamFailure::RegionFile(world_directory_error(error, Operation::Read)))?
    {
        return Ok(false);
    }
    let region_paths = paths
        .region_paths(region)
        .map_err(|error| StreamFailure::RegionFile(world_directory_error(error, Operation::Read)))?;
    ensure_region_cached_at(storage, heap, region_cache, region, &region_paths)
        .map_err(StreamFailure::RegionFile)?;
    let region_bytes = &region_cache
        .as_ref()
        .ok_or_else(|| StreamFailure::RegionFile(invalid_error(Operation::Read)))?
        .bytes();
    region_contains_chunk(region_bytes, position).map_err(StreamFailure::RegionFile)
}

fn complete_streaming_generated_chunk(
    chunks: &mut ChunkStore,
    chunk_handles: &mut Vec<ChunkHandle>,
    generator: &LegacyOverworldGenerator,
    heap: &mut HeapAccounting,
    handle: ChunkHandle,
    position: ChunkPos,
    pending: &PendingChunkGeneration,
) -> Result<StreamChunkSource, StreamFailure> {
    generator
        .publish_chunk_generation(chunks, handle, pending)
        .map_err(StreamFailure::Generation)?;
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks
            .advance_lifecycle(handle, state)
            .map_err(StreamFailure::ProtectedChunk)?;
    }
    rebuild_runtime_skylight_sections(chunks, &[handle], heap)
        .map_err(StreamFailure::Lighting)?;
    chunk_handles.push(handle);
    let neighborhood = ready_chunk_neighborhood(chunks, chunk_handles, position)
        .map_err(StreamFailure::Lighting)?;
    rebuild_runtime_skylight_sections(chunks, &neighborhood, heap)
        .map_err(StreamFailure::Lighting)?;
    Ok(StreamChunkSource::Generated)
}

fn load_streaming_chunk(
    chunks: &mut ChunkStore,
    chunk_handles: &mut Vec<ChunkHandle>,
    region_cache: &mut Option<CachedRegion>,
    generator: &mut Option<LegacyOverworldGenerator>,
    generated_paths: Option<&LegacyWorldPaths>,
    fluid_ticks: &mut FluidTickQueue,
    current_tick: u64,
    io: (&mut PspStorage, &mut HeapAccounting),
    position: ChunkPos,
) -> Result<StreamChunkSource, StreamFailure> {
    let (storage, heap) = io;
    if let Some(generator) = generator.as_mut() {
        if let Some(paths) = generated_paths {
            let region = position.region_and_local().0;
            let region_exists = paths.region_exists(storage, region).map_err(|error| {
                StreamFailure::RegionFile(world_directory_error(error, Operation::Read))
            })?;
            if region_exists {
                let region_paths = paths.region_paths(region).map_err(|error| {
                    StreamFailure::RegionFile(world_directory_error(error, Operation::Read))
                })?;
                ensure_region_cached_at(storage, heap, region_cache, region, &region_paths)
                    .map_err(StreamFailure::RegionFile)?;
                let region_bytes = &region_cache
                    .as_ref()
                    .ok_or_else(|| StreamFailure::RegionFile(invalid_error(Operation::Read)))?
                    .bytes();
                if region_contains_chunk(region_bytes, position)
                    .map_err(StreamFailure::RegionFile)?
                {
                    let report = import_region_chunk(region_bytes, position, chunks)
                        .map_err(StreamFailure::Import)?;
                    schedule_loaded_fluid_ticks(fluid_ticks, &report.fluid_ticks, current_tick)
                        .map_err(StreamFailure::FluidQueue)?;
                    for state in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                        chunks
                            .advance_lifecycle(report.handle, state)
                            .map_err(StreamFailure::ProtectedChunk)?;
                    }
                    chunk_handles.push(report.handle);
                    return Ok(StreamChunkSource::Anvil);
                }
            }
        }

        let handle = chunks
            .request_chunk(position)
            .map_err(StreamFailure::ProtectedChunk)?;
        if let Err(error) = generator.populate_chunk_store(chunks, handle, position) {
            let _ = chunks.evict_clean(handle);
            return Err(StreamFailure::Generation(error));
        }
        for state in [
            ChunkLifecycle::Lighting,
            ChunkLifecycle::MeshPending,
            ChunkLifecycle::Ready,
        ] {
            chunks
                .advance_lifecycle(handle, state)
                .map_err(StreamFailure::ProtectedChunk)?;
        }
        rebuild_runtime_skylight_sections(chunks, &[handle], heap)
            .map_err(StreamFailure::Lighting)?;
        chunk_handles.push(handle);
        let neighborhood = ready_chunk_neighborhood(chunks, chunk_handles, position)
            .map_err(StreamFailure::Lighting)?;
        rebuild_runtime_skylight_sections(chunks, &neighborhood, heap)
            .map_err(StreamFailure::Lighting)?;
        return Ok(StreamChunkSource::Generated);
    }

    let region = position.region_and_local().0;
    ensure_region_cached(storage, heap, region_cache, region).map_err(StreamFailure::RegionFile)?;
    let region_bytes = region_cache
        .as_ref()
        .ok_or_else(|| StreamFailure::RegionFile(invalid_error(Operation::Read)))?
        .bytes();
    match import_region_chunk(region_bytes, position, chunks) {
        Ok(report) => {
            schedule_loaded_fluid_ticks(fluid_ticks, &report.fluid_ticks, current_tick)
                .map_err(StreamFailure::FluidQueue)?;
            for state in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                chunks
                    .advance_lifecycle(report.handle, state)
                    .map_err(StreamFailure::ProtectedChunk)?;
            }
            chunk_handles.push(report.handle);
            Ok(StreamChunkSource::Anvil)
        }
        Err(error) => {
            if let Ok(handle) = chunks.request_chunk(position) {
                let _ = chunks.evict_clean(handle);
            }
            Err(StreamFailure::Import(error))
        }
    }
}

fn ready_chunk_neighborhood(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
    center: ChunkPos,
) -> PlatformResult<Vec<ChunkHandle>> {
    let mut neighborhood = Vec::new();
    neighborhood
        .try_reserve_exact(9)
        .map_err(|_| allocation_error())?;
    for &handle in handles {
        if chunks.lifecycle(handle).map_err(chunk_error)? != ChunkLifecycle::Ready {
            continue;
        }
        let position = chunks.position(handle).map_err(chunk_error)?;
        if position.x.abs_diff(center.x) <= 1 && position.z.abs_diff(center.z) <= 1 {
            neighborhood.push(handle);
        }
    }
    if neighborhood.len() > 9 {
        return Err(invalid_error(Operation::Memory));
    }
    Ok(neighborhood)
}

/// Rebuild and commit legacy SkyLight for one loaded chunk group.
///
/// Generated chunks have no Anvil light arrays until this bounded rebuild is
/// performed. For streamed chunks the caller supplies the ready 3x3 resident
/// neighborhood so sunlight can propagate across loaded chunk boundaries.
fn rebuild_runtime_skylight_sections(
    chunks: &mut ChunkStore,
    handles: &[ChunkHandle],
    heap: &mut HeapAccounting,
) -> PlatformResult<()> {
    if handles.is_empty() {
        return Ok(());
    }
    if handles.len() > 9 {
        return Err(invalid_error(Operation::Memory));
    }

    let scratch_bytes = skylight_rebuild_scratch_budget(chunks, handles)?;
    heap.reserve(scratch_bytes)?;
    let result = rebuild_runtime_skylight_sections_reserved(chunks, handles);
    let release = heap.release(scratch_bytes);
    match (result, release) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn skylight_rebuild_scratch_budget(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
) -> PlatformResult<u64> {
    let mut block_section_count = 0_u64;
    let mut exported_light_section_count = 0_u64;
    for &handle in handles {
        for section_y in 0..16 {
            let has_blocks = chunks
                .section_storage_kind(handle, section_y)
                .map_err(chunk_error)?
                .is_some();
            let has_light = chunks
                .section_has_light_storage(handle, section_y)
                .map_err(chunk_error)?;
            if has_blocks {
                block_section_count = block_section_count
                    .checked_add(1)
                    .ok_or_else(|| invalid_error(Operation::Heap))?;
            }
            if has_blocks || has_light {
                exported_light_section_count = exported_light_section_count
                    .checked_add(1)
                    .ok_or_else(|| invalid_error(Operation::Heap))?;
            }
        }
    }

    // Bound exported arrays, Vec headers, the update list, and up to 2×
    // capacity rounding for the legacy propagation VecDeque. This peak is
    // transient but still counts against the project's 32 MiB heap ledger.
    let block_array_bytes = block_section_count
        .checked_mul(8192 + core::mem::size_of::<LegacySectionBlockArrays>() as u64)
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let light_array_bytes = exported_light_section_count
        .checked_mul(4096 + core::mem::size_of::<LegacySectionLightArrays>() as u64)
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let update_bytes = block_section_count
        .checked_mul(core::mem::size_of::<LightSectionUpdate<'static>>() as u64)
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let queue_bytes = block_section_count
        .checked_mul(4096)
        .and_then(|cells| cells.checked_mul(core::mem::size_of::<u32>() as u64))
        .and_then(|bytes| bytes.checked_mul(2))
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let queued_bitmap_bytes = u64::try_from(handles.len())
        .ok()
        .and_then(|count| count.checked_mul(16 * 4096 / 8))
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    let per_chunk_headers = u64::try_from(handles.len())
        .ok()
        .and_then(|count| {
            count.checked_mul(
                4096 + core::mem::size_of::<LegacyChunkBlockArrays>() as u64
                    + core::mem::size_of::<Vec<LegacySectionLightArrays>>() as u64,
            )
        })
        .ok_or_else(|| invalid_error(Operation::Heap))?;
    16_384_u64
        .checked_add(block_array_bytes)
        .and_then(|bytes| bytes.checked_add(light_array_bytes))
        .and_then(|bytes| bytes.checked_add(update_bytes))
        .and_then(|bytes| bytes.checked_add(queue_bytes))
        .and_then(|bytes| bytes.checked_add(queued_bitmap_bytes))
        .and_then(|bytes| bytes.checked_add(per_chunk_headers))
        .ok_or_else(|| invalid_error(Operation::Heap))
}

fn rebuild_runtime_skylight_sections_reserved(
    chunks: &mut ChunkStore,
    handles: &[ChunkHandle],
) -> PlatformResult<()> {
    let mut block_arrays = Vec::new();
    let mut light_arrays = Vec::new();
    block_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| allocation_error())?;
    light_arrays
        .try_reserve_exact(handles.len())
        .map_err(|_| allocation_error())?;
    for &handle in handles {
        let blocks = export_chunk_block_arrays(chunks, handle)
            .map_err(|_| invalid_error(Operation::Read))?;
        let mut lighting = export_chunk_light_arrays(chunks, handle, &blocks)
            .map_err(|_| invalid_error(Operation::Read))?;
        // The oracle skylight helper accepts only sections containing blocks.
        // Preserve existing light-only sections without changing their data.
        lighting.retain(|light| blocks.sections.iter().any(|block| block.y == light.y));
        block_arrays.push(blocks);
        light_arrays.push(lighting);
    }

    let mut opacity_by_block_id = [0_u8; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *opacity = properties.light_opacity;
        }
    }

    if handles.len() == 1 {
        rebuild_legacy_skylight(&block_arrays[0], &mut light_arrays[0], &opacity_by_block_id)
            .map_err(|_| invalid_error(Operation::Render))?;
    } else {
        let mut skylight_chunks = Vec::new();
        skylight_chunks
            .try_reserve_exact(handles.len())
            .map_err(|_| allocation_error())?;
        for (blocks, lighting) in block_arrays.iter().zip(&mut light_arrays) {
            skylight_chunks.push(LegacySkylightChunk::new(blocks, lighting));
        }
        rebuild_legacy_skylight_chunks(&mut skylight_chunks, &opacity_by_block_id)
            .map_err(|_| invalid_error(Operation::Render))?;
    }

    let update_count = light_arrays.iter().map(Vec::len).sum();
    let mut updates = Vec::new();
    updates
        .try_reserve_exact(update_count)
        .map_err(|_| allocation_error())?;
    for (&handle, sections) in handles.iter().zip(&light_arrays) {
        for section in sections {
            updates.push(LightSectionUpdate::new(
                handle,
                section.y,
                &section.block_light,
                &section.sky_light,
            ));
        }
    }
    chunks
        .replace_section_lights_many(&updates)
        .map_err(chunk_error)
}

fn find_safe_spawn(chunks: &ChunkStore, center_x: i32, center_z: i32) -> PlatformResult<DVec3> {
    for radius in 0..=16_i32 {
        for offset_z in -radius..=radius {
            for offset_x in -radius..=radius {
                if offset_x.abs().max(offset_z.abs()) != radius {
                    continue;
                }
                let x = center_x + offset_x;
                let z = center_z + offset_z;
                for ground_y in (0..254).rev() {
                    let BlockQuery::Loaded(ground) = chunks.block(BlockPos::new(x, ground_y, z))
                    else {
                        continue;
                    };
                    let ground_id = ground.legacy_id().raw();
                    if ground.raw() == 0 || matches!(ground_id, 8..=11) {
                        continue;
                    }
                    if chunks.block(BlockPos::new(x, ground_y + 1, z))
                        != BlockQuery::Loaded(BlockState::from_raw(0))
                        || chunks.block(BlockPos::new(x, ground_y + 2, z))
                            != BlockQuery::Loaded(BlockState::from_raw(0))
                    {
                        continue;
                    }
                    return Ok(DVec3::new(
                        f64::from(x) + 0.5,
                        f64::from(ground_y + 1),
                        f64::from(z) + 0.5,
                    ));
                }
            }
        }
    }
    Err(invalid_error(Operation::Read))
}

struct RuntimeStats {
    fps: u32,
    tps: u32,
    frame_micros: u64,
    frames_in_window: u32,
    ticks_in_window: u32,
    window_started: u64,
    last_log: u64,
    startup_memory: rustcraft_platform_api::MemorySnapshot,
    lowest_free_ram: u64,
    lowest_largest_block: u64,
    tracked_bytes: u64,
    last_memory: rustcraft_platform_api::MemorySnapshot,
    input_edges: u64,
    interaction_rejects: u64,
}

impl RuntimeStats {
    fn new(now: u64, memory: rustcraft_platform_api::MemorySnapshot) -> Self {
        Self {
            fps: 0,
            tps: 0,
            frame_micros: 0,
            frames_in_window: 0,
            ticks_in_window: 0,
            window_started: now,
            last_log: now,
            startup_memory: memory,
            lowest_free_ram: memory.free_user_ram,
            lowest_largest_block: memory.largest_contiguous_user_ram,
            tracked_bytes: 0,
            last_memory: memory,
            input_edges: 0,
            interaction_rejects: 0,
        }
    }

    fn observe_memory(&mut self, memory: rustcraft_platform_api::MemorySnapshot) {
        self.lowest_free_ram = self.lowest_free_ram.min(memory.free_user_ram);
        self.lowest_largest_block = self
            .lowest_largest_block
            .min(memory.largest_contiguous_user_ram);
        self.last_memory = memory;
        self.tracked_bytes = memory.tracked_heap_bytes;
    }

    fn update_window(&mut self, now: u64) -> bool {
        let elapsed = now.saturating_sub(self.window_started);
        if elapsed < METRIC_INTERVAL_MICROS {
            return false;
        }
        self.fps = (u64::from(self.frames_in_window) * 1_000_000 / elapsed) as u32;
        self.tps = (u64::from(self.ticks_in_window) * 1_000_000 / elapsed) as u32;
        self.frames_in_window = 0;
        self.ticks_in_window = 0;
        self.window_started = now;
        true
    }
}

/// Runs until the HOME callback or a one-second Start hold requests shutdown.
pub fn run() -> PlatformResult<()> {
    MESH_FAILURE.clear();
    let mut storage = PspStorage;
    let mut log = SessionLog::open(&mut storage);
    log.startup_stage(&mut storage, "run_enter");
    let result = run_loop(&mut storage, &mut log);
    if let Some([stage, code, chunk_x, chunk_z, section_y, pass, vertices]) = MESH_FAILURE.take() {
        log.line(
            &mut storage,
            format_args!(
                "mesh_failure,stage={},code={},chunk_x={},chunk_z={},section_y={},pass={},vertices={}",
                mesh_failure_stage_name(stage),
                code,
                chunk_x,
                chunk_z,
                section_y,
                pass,
                vertices
            ),
        );
    }
    match result {
        Ok(()) => log.line(&mut storage, "shutdown,clean=true,reason=user_exit"),
        Err(error) => log.line(
            &mut storage,
            format_args!(
                "runtime_error,operation={:?},kind={:?},code={}",
                error.operation, error.kind, error.code
            ),
        ),
    }
    let log_flushed = log.flush(&mut storage);
    let log_close = log.close(&mut storage);
    if let Some(error) = log.last_error {
        psp::dprintln!(
            "RUSTCRAFT_LOG_ERROR operation={:?} kind={:?} code={:#x}",
            error.operation,
            error.kind,
            error.code as u32
        );
    }
    if result.is_ok() && log_flushed && log_close.is_ok() {
        psp::dprintln!("RUSTCRAFT_INTERACTIVE_CLEAN_EXIT path={}", LOG_PATH);
    }
    result?;
    log_close
}

fn mesh_failure_stage_name(stage: i32) -> &'static str {
    match stage {
        1 => "chunk_build",
        2 => "mesh_contract",
        3 => "renderer_upload",
        4 => "progress_screen",
        _ => "unknown",
    }
}

fn select_creative_world(
    storage: &mut PspStorage,
    renderer: &mut HardwareRenderer,
    input: &mut InputTracker<PspInput>,
    lifecycle: &mut PspLifecycle,
    clock: &mut MonotonicClock<PspClock>,
    slots: CreativeWorldSlots,
    log: &mut SessionLog,
) -> PlatformResult<Option<(CreativeWorldSlot, i64, Buttons)>> {
    if cfg!(any(
        feature = "glass-preview",
        feature = "glass-preview-empty",
        feature = "glass-preview-opaque"
    )) {
        let slot = CreativeWorldSlot::new(0).ok_or_else(|| invalid_error(Operation::Open))?;
        log.line(storage, "glass_preview,world_slot=0,seed=3,menu=skipped");
        log.flush(storage);
        return Ok(Some((slot, RUNTIME_WORLD_SEED, Buttons::NONE)));
    }
    let mut menu = CreativeWorldMenu::new(RUNTIME_WORLD_SEED);
    let mut controller = ControllerMapper::default();
    controller.switch_context(InputContext::MainMenu, Buttons::NONE);
    let (camera, transform) = world_menu_camera_and_transform()?;
    let mut hud = world_menu_hud(&menu, slots)?;
    let mut hud_mesh = upload_hud(renderer, &hud)?;
    let mut repeat_at = 0_u64;

    let mut occupied = 0_u8;
    for index in 0..CreativeWorldCatalog::SLOT_COUNT {
        if let Some(slot) = CreativeWorldSlot::new(index)
            && slots.contains(slot)
        {
            occupied |= 1 << index;
        }
    }
    log.line(
        storage,
        format_args!("world_menu,opened=true,occupied_mask={occupied:02x}"),
    );
    log.flush(storage);
    psp::dprintln!("RUSTCRAFT_WORLD_MENU_READY occupied={occupied:02x}");
    loop {
        let events = lifecycle.poll_events()?;
        if events.contains(LifecycleEvents::EXIT_REQUESTED) {
            renderer.release_mesh(hud_mesh)?;
            return Ok(None);
        }
        if events.contains(LifecycleEvents::SUSPENDED) {
            controller.reset_after_suspend();
        }
        if events.contains(LifecycleEvents::RESUMED) {
            let _ = clock.now_micros()?;
        }

        let input_state = input.sample()?;
        let now = clock.now_micros()?;
        let mapped = controller.update(input_state, now);
        let mut redraw = false;

        if mapped.menu_navigation == 0 {
            repeat_at = 0;
        } else if now >= repeat_at {
            menu.navigate(mapped.menu_navigation);
            repeat_at = now.saturating_add(180_000);
            redraw = true;
        }

        if menu.editing_seed() {
            let left = input_state.pressed.contains(Buttons::LEFT);
            let right = input_state.pressed.contains(Buttons::RIGHT);
            if left != right {
                menu.change_step(if right { 1 } else { -1 });
                redraw = true;
            }
        }

        if mapped.menu_confirm {
            let slot = CreativeWorldSlot::new(menu.selected_slot())
                .ok_or_else(|| invalid_error(Operation::Input))?;
            let exists = slots.contains(slot);
            if let Some(decision) = menu.confirm(exists) {
                let (selected_slot, seed) = match decision {
                    CreativeWorldDecision::Open { slot } => (
                        CreativeWorldSlot::new(slot)
                            .ok_or_else(|| invalid_error(Operation::Input))?,
                        RUNTIME_WORLD_SEED,
                    ),
                    CreativeWorldDecision::Create { slot, seed } => (
                        CreativeWorldSlot::new(slot)
                            .ok_or_else(|| invalid_error(Operation::Input))?,
                        seed,
                    ),
                };
                log.line(
                    storage,
                    format_args!(
                        "world_menu,action={},slot={},seed={}",
                        if matches!(decision, CreativeWorldDecision::Open { .. }) {
                            "open"
                        } else {
                            "create"
                        },
                        selected_slot.display_number(),
                        seed
                    ),
                );
                log.flush(storage);
                renderer.release_mesh(hud_mesh)?;
                return Ok(Some((selected_slot, seed, input_state.held)));
            }
            redraw = true;
        }

        if mapped.menu_back {
            if menu.cancel_seed_edit() {
                redraw = true;
            } else {
                renderer.release_mesh(hud_mesh)?;
                return Ok(None);
            }
        }

        if redraw {
            hud = world_menu_hud(&menu, slots)?;
            hud_mesh = replace_hud(renderer, hud_mesh, &hud)?;
        }

        renderer.begin_frame(&camera, rgba(20, 28, 44, 255))?;
        renderer.draw_mesh(hud_mesh, &transform)?;
        renderer.submit_frame()?;
    }
}

fn world_menu_hud(menu: &CreativeWorldMenu, slots: CreativeWorldSlots) -> PlatformResult<HudText> {
    let mut text = HudText::new();
    text.push(format_args!("RUSTCRAFT PSP CREATIVE"))?;
    for index in 0..CreativeWorldCatalog::SLOT_COUNT {
        let slot = CreativeWorldSlot::new(index).ok_or_else(|| invalid_error(Operation::Input))?;
        let marker = if menu.selected_slot() == index {
            ">"
        } else {
            " "
        };
        let state = if slots.contains(slot) {
            "SAVED"
        } else {
            "EMPTY"
        };
        text.push(format_args!(
            "{marker} {} {} {state}",
            index + 1,
            creative_slot_name(index)
        ))?;
    }
    text.push(format_args!(
        "NEW SEED {} STEP {}",
        menu.seed(),
        menu.seed_step()
    ))?;
    if menu.editing_seed() {
        text.push(format_args!("UP/DOWN SEED LEFT/RIGHT STEP CROSS CREATE"))?;
    } else {
        text.push(format_args!("UP/DOWN SLOT CROSS OPEN/CREATE CIRCLE EXIT"))?;
    }
    Ok(text)
}

fn world_menu_camera_and_transform() -> PlatformResult<(Camera, Matrix4)> {
    let menu_player =
        PlayerController::new_with_vertical_state(DVec3::new(0.5, 64.0, 0.5), 0.0, true)
            .map_err(player_error)?;
    let player_view = menu_player.view().map_err(player_error)?;
    let camera = Camera::new(
        62.0,
        480.0 / 272.0,
        0.1,
        16.0,
        player_view.eye,
        player_view.target,
        player_view.up,
    )?;
    Ok((camera, hud_model(&player_view)?))
}

struct WorldLoadingScreen {
    camera: Camera,
    transform: Matrix4,
    mesh: Option<rustcraft_platform_api::MeshHandle>,
    submitted_frames: u32,
    stage_frames: u32,
    stage: &'static str,
    completed: usize,
    total: usize,
}

impl WorldLoadingScreen {
    fn new(camera: Camera, transform: Matrix4) -> Self {
        Self {
            camera,
            transform,
            mesh: None,
            submitted_frames: 0,
            stage_frames: 0,
            stage: "opening",
            completed: 0,
            total: 0,
        }
    }

    fn present(
        &mut self,
        renderer: &mut HardwareRenderer,
        stage: &'static str,
        completed: usize,
        total: usize,
    ) -> PlatformResult<()> {
        let mut text = HudText::new();
        text.push(format_args!("RUSTCRAFT PSP CREATIVE"))?;
        text.push(format_args!("LOADING WORLD"))?;
        text.push(format_args!("{}", loading_stage_label(stage)))?;
        if total > 0 {
            text.push(format_args!("{completed:03}/{total:03}"))?;
        }
        text.push(format_args!("PLEASE WAIT"))?;
        let vertices = build_hud_vertices_without_crosshair(&text)?;

        if let Some(previous) = self.mesh.take() {
            renderer.release_mesh(previous)?;
        }
        let mesh = renderer.upload_mesh(MeshData::new(&vertices, None, RenderPass::Cutout)?)?;
        let draw_result = (|| {
            renderer.begin_frame(&self.camera, rgba(20, 28, 44, 255))?;
            renderer.draw_mesh(mesh, &self.transform)?;
            renderer.submit_frame()?;
            Ok(())
        })();
        if let Err(error) = draw_result {
            let _ = renderer.release_mesh(mesh);
            return Err(error);
        }

        self.mesh = Some(mesh);
        self.submitted_frames = self.submitted_frames.saturating_add(1);
        self.stage_frames = if self.stage == stage {
            self.stage_frames.saturating_add(1)
        } else {
            1
        };
        self.stage = stage;
        self.completed = completed;
        self.total = total;
        Ok(())
    }

    fn release(&mut self, renderer: &mut HardwareRenderer) -> PlatformResult<()> {
        if let Some(mesh) = self.mesh.take() {
            renderer.release_mesh(mesh)?;
        }
        Ok(())
    }
}

fn loading_stage_label(stage: &str) -> &'static str {
    match stage {
        "opening" => "OPENING WORLD",
        "terrain" => "GENERATING TERRAIN",
        "textures" => "LOADING TEXTURES",
        "meshes" => "BUILDING MESHES",
        _ => "PREPARING WORLD",
    }
}

fn creative_slot_name(slot: u8) -> &'static str {
    match slot {
        0 => "CREATIVE",
        1 => "CREATIVE_02",
        2 => "CREATIVE_03",
        3 => "CREATIVE_04",
        4 => "CREATIVE_05",
        5 => "CREATIVE_06",
        6 => "CREATIVE_07",
        _ => "CREATIVE_08",
    }
}

fn upload_hud(
    renderer: &mut HardwareRenderer,
    hud: &HudText,
) -> PlatformResult<rustcraft_platform_api::MeshHandle> {
    let vertices = build_hud_vertices_without_crosshair(hud)?;
    renderer.upload_mesh(MeshData::new(&vertices, None, RenderPass::Cutout)?)
}

fn replace_hud(
    renderer: &mut HardwareRenderer,
    previous: rustcraft_platform_api::MeshHandle,
    hud: &HudText,
) -> PlatformResult<rustcraft_platform_api::MeshHandle> {
    renderer.release_mesh(previous)?;
    upload_hud(renderer, hud)
}

fn run_loop(storage: &mut PspStorage, log: &mut SessionLog) -> PlatformResult<()> {
    let mut heap = HeapAccounting::new(32 * 1024 * 1024);
    log.startup_stage(storage, "memory_snapshot_begin");
    let startup_memory = memory_snapshot(&heap)?;
    log.startup_stage(storage, "memory_snapshot_ready");
    let mut clock = MonotonicClock::new(PspClock);
    log.startup_stage(storage, "clock_begin");
    let started = clock.now_micros()?;
    log.startup_stage(storage, "clock_ready");
    log.line(
        storage,
        format_args!(
            "session,build={},config={},profile=1.5.2-target,firmware=0x{:08x},model=not_exposed,started_us={},free_ram={},largest_block={},edram={}",
            BUILD_ID,
            if cfg!(feature = "generated-world") {
                "interactive_generated_world_menu_5x5"
            } else {
                "interactive_saved_5x5"
            },
            unsafe { psp::sys::sceKernelDevkitVersion() },
            started,
            startup_memory.free_user_ram,
            startup_memory.largest_contiguous_user_ram,
            startup_memory.vram_capacity
        ),
    );
    log.line(
        storage,
        format_args!(
            "controls,nub=move,dpad_left_right=yaw,dpad_up_down=pitch,L=hotbar_previous,R=hotbar_next,cross=use_place,circle=attack_mine,square=sneak,triangle=jump,L_R_chord=inventory_toggle_and_drop,select={},start=pause,HOME=system_exit,chord_window_us=80000",
            if cfg!(feature = "framebuffer-snapshot") {
                "framebuffer_capture"
            } else {
                "quick_actions"
            }
        ),
    );

    log.startup_stage(storage, "diagnostics_begin");
    let mut initial_diagnostics = PspDiagnostics::new(&heap);
    let initial_memory = initial_diagnostics.memory_snapshot()?;
    log.startup_stage(storage, "diagnostics_ready");
    let mut stats = RuntimeStats::new(started, initial_memory);
    log.startup_stage(storage, "renderer_begin");
    let mut renderer = Box::try_new(HardwareRenderer::new()?).map_err(|_| allocation_error())?;
    log.startup_stage(storage, "renderer_ready");
    log.startup_stage(storage, "input_begin");
    let mut input = InputTracker::new(PspInput::initialize()?);
    log.startup_stage(storage, "input_ready");
    log.startup_stage(storage, "lifecycle_begin");
    let mut lifecycle = PspLifecycle::register()?;
    log.startup_stage(storage, "lifecycle_ready");
    let world_catalog = if cfg!(feature = "generated-world") {
        log.startup_stage(storage, "world_catalog_begin");
        let catalog = CreativeWorldCatalog::new(WORLD_PROFILE_DIRECTORY)
            .map_err(|error| world_directory_error(error, Operation::Open))?;
        log.startup_stage(storage, "world_catalog_ready");
        Some(catalog)
    } else {
        None
    };
    let menu_selection = if let Some(catalog) = world_catalog.as_ref() {
        log.startup_stage(storage, "world_scan_begin");
        let slots = catalog
            .scan(storage)
            .map_err(|error| world_directory_error(error, Operation::Read))?;
        log.startup_stage(storage, "world_scan_ready");
        log.startup_stage(storage, "world_menu_begin");
        let selected = select_creative_world(
            storage,
            &mut renderer,
            &mut input,
            &mut lifecycle,
            &mut clock,
            slots,
            log,
        )?;
        log.startup_stage(storage, "world_menu_returned");
        if selected.is_none() {
            return Ok(());
        }
        selected
    } else {
        None
    };
    let menu_held = menu_selection.map_or(Buttons::NONE, |selection| selection.2);
    let mut loading_screen = if menu_selection.is_some() {
        let (camera, transform) = world_menu_camera_and_transform()?;
        let mut screen = WorldLoadingScreen::new(camera, transform);
        screen.present(&mut renderer, "opening", 0, 0)?;
        log.line(
            storage,
            "world_loading,stage=opening,completed=0,total=0,frames=1,frame_submitted=true",
        );
        log.flush(storage);
        Some(screen)
    } else {
        None
    };
    let mut generated_session = if cfg!(feature = "generated-world") {
        let (slot, requested_seed, _) =
            menu_selection.ok_or_else(|| invalid_error(Operation::Open))?;
        let now_millis = wall_clock_unix_millis()?;
        let paths = world_catalog
            .as_ref()
            .ok_or_else(|| invalid_error(Operation::Open))?
            .world_paths(slot)
            .map_err(|error| world_directory_error(error, Operation::Open))?;
        log.startup_stage(storage, "world_open_begin");
        let opened = paths
            .open_or_initialize_world(
                storage,
                generated_world_data(
                    requested_seed,
                    DVec3::new(0.5, 64.0, 0.5),
                    now_millis,
                    LegacyWorldTime::default(),
                )?,
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .map_err(|error| world_directory_error(error, Operation::Open))?;
        log.startup_stage(storage, "world_metadata_opened");
        let startup = paths
            .load_world_startup(
                storage,
                opened.seed,
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .map_err(|error| world_directory_error(error, Operation::Read))?;
        let world_time = startup.time;
        if startup.recovered() {
            log.line(storage, "world_metadata,recovered=level.dat_old");
        }
        paths
            .write_session_lock(storage, now_millis)
            .map_err(|error| world_directory_error(error, Operation::Write))?;
        let player = paths
            .load_player_state(
                storage,
                RUNTIME_PLAYER_NAME,
                NbtLimits::DEFAULT,
                CompressionLimits::DEFAULT,
            )
            .map_err(|error| world_directory_error(error, Operation::Read))?;
        log.startup_stage(storage, "world_player_loaded");
        log.line(
            storage,
            format_args!(
                "world_metadata,created={},seed={},path={}",
                opened.created,
                opened.seed,
                paths.root()
            ),
        );
        Some(GeneratedWorldSession {
            startup,
            paths,
            seed: opened.seed,
            world_time: WorldClock::new(world_time.time, world_time.day_time),
            world_weather: WorldWeather::from_saved_state(
                world_time.rain_time,
                world_time.raining,
                world_time.thunder_time,
                world_time.thundering,
            ),
            world_random: JavaRandom::new(opened.seed),
            created: opened.created,
            player,
        })
    } else {
        None
    };
    let generated_seed = generated_session
        .as_ref()
        .map_or(RUNTIME_WORLD_SEED, |session| session.seed);
    let (mut world, spawn) = if cfg!(feature = "generated-world") {
        log.startup_stage(storage, "world_build_begin");
        log.line(
            storage,
            format_args!("session,world_mode=generated,seed={generated_seed}"),
        );
        let loading = loading_screen
            .as_mut()
            .ok_or_else(|| invalid_error(Operation::Render))?;
        let built = InteractiveWorld::build_generated(
            generated_session
                .as_ref()
                .ok_or_else(|| invalid_error(Operation::Open))?,
            storage,
            &mut heap,
            log,
            &mut renderer,
            loading,
        )?;
        log.line(
            storage,
            format_args!(
                "world_loading,stage=terrain,completed={},total={},frames={},frame_submitted={}",
                loading.completed,
                loading.total,
                loading.stage_frames,
                loading.stage_frames > 0
            ),
        );
        log.flush(storage);
        built
    } else {
        log.line(storage, "session,world_mode=saved_anvil");
        InteractiveWorld::build_saved(storage, &mut heap, log)?
    };
    if let Some(session) = generated_session.as_mut()
        && session.created
    {
        let now_millis = wall_clock_unix_millis()?;
        save_generated_world_metadata(storage, session, spawn, now_millis)?;
    }
    log.startup_stage(storage, "world_ready");
    if let Some(loading) = loading_screen.as_mut() {
        loading.present(&mut renderer, "textures", 0, 0)?;
        log.line(
            storage,
            format_args!(
                "world_loading,stage=textures,completed=0,total=0,frames={},frame_submitted=true",
                loading.stage_frames
            ),
        );
        log.flush(storage);
    }
    log.startup_stage(storage, "texture_upload_begin");
    let mut texture_pixels =
        Box::<AlignedTexture>::try_new_uninit().map_err(|_| allocation_error())?;
    // Initialize directly in the aligned heap allocation. Constructing the
    // 128 KiB array as a value would create a large temporary on the PSP stack.
    unsafe {
        core::ptr::write_bytes(
            texture_pixels.as_mut_ptr().cast::<u8>(),
            0,
            RENDERER_TEXTURE_BYTES,
        );
    }
    let mut texture_pixels = unsafe { texture_pixels.assume_init() };
    read_original_atlas(storage, &mut texture_pixels.0)?;
    let texture = renderer.upload_texture(TextureData::new(
        TEXTURE_ATLAS_WIDTH,
        TEXTURE_ATLAS_HEIGHT,
        TEXTURE_ATLAS_WIDTH,
        TextureFormat::Rgba8888,
        &texture_pixels.0,
    )?)?;
    let liquid_animation_bundle = read_optional_liquid_animation_bundle(storage, log);
    let mut liquid_animation_frames = [0_u8; LIQUID_ANIMATION_COUNT];
    read_original_hotbar_texture(storage, &mut texture_pixels.0)?;
    let hotbar_texture = renderer.upload_texture(TextureData::new(
        HOTBAR_TEXTURE_WIDTH,
        HOTBAR_TEXTURE_HEIGHT,
        HOTBAR_TEXTURE_WIDTH,
        TextureFormat::Rgba8888,
        &texture_pixels.0[..HOTBAR_TEXTURE_BYTES],
    )?)?;
    let inventory_panel_vertices = {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(CREATIVE_INVENTORY_PANEL_BYTES)
            .map_err(|_| allocation_error())?;
        pixels.resize(CREATIVE_INVENTORY_PANEL_BYTES, 0);
        read_original_creative_inventory_panel(storage, &mut pixels)?;
        build_creative_inventory_panel_vertices(&pixels)?
    };
    let inventory_tabs_raster_rectangles = {
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(CREATIVE_INVENTORY_TAB_TEXTURE_BYTES)
            .map_err(|_| allocation_error())?;
        pixels.resize(CREATIVE_INVENTORY_TAB_TEXTURE_BYTES, 0);
        read_original_creative_inventory_tabs(storage, &mut pixels)?;
        merge_rgba8888_runs(
            CREATIVE_INVENTORY_TAB_TEXTURE_WIDTH,
            CREATIVE_INVENTORY_TAB_TEXTURE_HEIGHT,
            &pixels,
        )
        .map_err(|_| allocation_error())?
    };
    let inventory_panel_mesh = renderer.upload_mesh(MeshData::new(
        &inventory_panel_vertices,
        None,
        RenderPass::Translucent,
    )?)?;
    drop(inventory_panel_vertices);
    let inventory_dim_vertices = build_inventory_dim_vertices()?;
    let inventory_dim_mesh = renderer.upload_mesh(MeshData::new(
        &inventory_dim_vertices,
        None,
        RenderPass::Translucent,
    )?)?;
    drop(inventory_dim_vertices);
    log.startup_stage(storage, "texture_upload_ready");
    let mesh_section_total = world.chunks.section_count();
    if let Some(loading) = loading_screen.as_mut() {
        loading.present(&mut renderer, "meshes", 0, mesh_section_total)?;
    }
    log.startup_stage(storage, "world_mesh_upload_begin");
    world.upload_meshes(&mut renderer, texture, loading_screen.as_mut())?;
    if let Some(loading) = loading_screen.as_mut() {
        log.line(
            storage,
            format_args!(
                "world_loading,stage=meshes,completed={},total={},frames={},frame_submitted={}",
                loading.completed,
                loading.total,
                loading.stage_frames,
                loading.stage_frames > 0
            ),
        );
        log.flush(storage);
        loading.release(&mut renderer)?;
    }
    log.startup_stage(storage, "world_mesh_upload_ready");
    let selection_vertices = selection_mesh_vertices()?;
    let selection_mesh = renderer.upload_mesh(MeshData::new(
        &selection_vertices,
        None,
        RenderPass::Cutout,
    )?)?;
    let hud_vertices = build_hud_vertices(&default_hud()?)?;
    let mut hud_mesh =
        renderer.upload_mesh(MeshData::new(&hud_vertices, None, RenderPass::Cutout)?)?;
    sync_heap_usage(&world, renderer.memory_bytes() as u64, &mut heap)?;
    stats.observe_memory(memory_snapshot(&heap)?);
    let simulation_started = clock.now_micros()?;
    let mut generated_autosave =
        IntervalTimer::new(GENERATED_AUTOSAVE_INTERVAL_MICROS, simulation_started)
            .ok_or_else(|| invalid_error(Operation::Clock))?;
    let mut tick_clock = TickClock::new();
    tick_clock
        .advance_to(simulation_started, 0)
        .map_err(tick_clock_error)?;
    let mut player = if let Some(saved) = generated_session
        .as_ref()
        .and_then(|session| session.player)
    {
        let mut restored = PlayerController::new_from_feet_with_state(
            DVec3::new(
                saved.motion.position[0],
                saved.motion.position[1],
                saved.motion.position[2],
            ),
            DVec3::new(
                saved.motion.motion[0],
                saved.motion.motion[1],
                saved.motion.motion[2],
            ),
            saved.motion.on_ground,
        )
        .map_err(player_error)?;
        restored
            .set_view_angles_degrees(saved.motion.rotation[0], saved.motion.rotation[1])
            .map_err(player_error)?;
        restored
    } else {
        PlayerController::new_from_feet_with_vertical_state(spawn, 0.0, true)
            .map_err(player_error)?
    };
    if cfg!(feature = "generated-world") {
        player.set_flight_allowed(true);
    }
    let mut collision_buffer = [Aabb::EMPTY; COLLISION_SHAPES];
    let mut target = None;
    let mut show_diagnostics = false;
    let mut quick_actions_open = false;
    let mut pause_open = false;
    let mut hotbar = if let Some(inventory) = generated_session
        .as_ref()
        .and_then(|session| session.player)
        .and_then(|saved| saved.inventory)
    {
        restore_creative_hotbar(inventory)?
    } else if cfg!(feature = "inventory-preview") {
        let mut slots = *CreativeHotbar::default().slots();
        slots[0] = None;
        CreativeHotbar::from_slots(slots, 0).map_err(|_| invalid_error(Operation::Render))?
    } else {
        CreativeHotbar::default()
    };
    let mut hotbar_icon_vertices = Vec::new();
    hotbar_icon_vertices
        .try_reserve_exact(HOTBAR_SLOT_COUNT * 18)
        .map_err(|_| allocation_error())?;
    build_hotbar_icon_vertices(&hotbar, &mut hotbar_icon_vertices)?;
    let mut hotbar_icon_mesh = if hotbar_icon_vertices.is_empty() {
        None
    } else {
        Some(renderer.upload_mesh(MeshData::new(
            &hotbar_icon_vertices,
            Some(texture),
            RenderPass::Translucent,
        )?)?)
    };
    let mut hotbar_bar_vertices = Vec::new();
    hotbar_bar_vertices
        .try_reserve_exact(12)
        .map_err(|_| allocation_error())?;
    build_hotbar_bar_vertices(hotbar.selected_slot(), &mut hotbar_bar_vertices)?;
    let mut hotbar_bar_mesh = renderer.upload_mesh(MeshData::new(
        &hotbar_bar_vertices,
        Some(hotbar_texture),
        RenderPass::Translucent,
    )?)?;
    let mut dropped_items = DroppedItemPool::<DROPPED_ITEM_CAPACITY>::new();
    let mut dropped_item_vertices = Vec::new();
    dropped_item_vertices
        .try_reserve_exact(DROPPED_ITEM_CAPACITY * 48)
        .map_err(|_| allocation_error())?;
    let mut dropped_item_mesh = None;
    let mut dropped_item_mesh_dirty = true;
    let mut dropped_item_mesh_view: Option<(i32, BlockPos)> = None;
    let mut creative_inventory = CreativeInventory::default();
    let mut inventory_icon_vertices = Vec::new();
    inventory_icon_vertices
        .try_reserve_exact((HOTBAR_SLOT_COUNT + 45 + 4) * 18)
        .map_err(|_| allocation_error())?;
    build_creative_inventory_icon_vertices(
        &creative_inventory,
        &hotbar,
        &mut inventory_icon_vertices,
    )?;
    let mut inventory_icon_mesh = Some(renderer.upload_mesh(MeshData::new(
        &inventory_icon_vertices,
        Some(texture),
        RenderPass::Translucent,
    )?)?);
    let mut inventory_cursor_vertices = Vec::new();
    inventory_cursor_vertices
        .try_reserve_exact(6)
        .map_err(|_| allocation_error())?;
    build_creative_inventory_cursor_vertices(
        creative_inventory.selection(),
        &creative_inventory,
        &mut inventory_cursor_vertices,
    )?;
    let mut inventory_cursor_mesh = Some(renderer.upload_mesh(MeshData::new(
        &inventory_cursor_vertices,
        Some(hotbar_texture),
        RenderPass::Translucent,
    )?)?);
    let mut inventory_tabs_vertices = Vec::new();
    inventory_tabs_vertices
        .try_reserve_exact(4096)
        .map_err(|_| allocation_error())?;
    build_creative_inventory_tab_vertices(
        &inventory_tabs_raster_rectangles,
        &creative_inventory,
        &mut inventory_tabs_vertices,
    )?;
    let mut inventory_tabs_mesh = Some(renderer.upload_mesh(MeshData::new(
        &inventory_tabs_vertices,
        None,
        RenderPass::Translucent,
    )?)?);
    log.startup_stage(storage, "gameplay_ui_ready");
    let mut inventory_open = cfg!(feature = "inventory-preview");
    let mut inventory_trace_pending = false;
    let mut inventory_widget_invalidation = InventoryWidgetInvalidation::default();
    let mut inventory_repeat_at = 0_u64;
    let mut controller = ControllerMapper::default();
    controller.switch_context(
        if inventory_open {
            InputContext::PlayerInventory
        } else {
            InputContext::Gameplay
        },
        menu_held,
    );
    if inventory_open {
        log.line(storage, "inventory_preview,open=true");
    }
    let mut action_stream = ActionStream::<GAME_INPUT_QUEUE_CAPACITY>::new();
    let mut button_state = TickButtonInput::<GAME_INPUT_QUEUE_CAPACITY>::new();
    let mut previous_gameplay_buttons = [false; 4];
    let mut dirty_mesh_sections = DirtyMeshQueue::new();
    let mut start_held_since = None;
    let mut exit_requested = false;
    let mut update_hud = true;
    let mut last_hud_update = simulation_started;
    let mut frame_metrics = FrameMetrics::default();
    let mut last_frame_started = simulation_started;
    let mut previous_held = menu_held;
    let mut last_render_layer_mode = None;
    #[cfg(any(
        feature = "glass-preview",
        feature = "glass-preview-empty",
        feature = "glass-preview-opaque"
    ))]
    let mut render_stats_logged = false;

    log.startup_stage(storage, "interactive_ready");
    #[cfg(feature = "framebuffer-snapshot")]
    {
        log.line(storage, "framebuffer_snapshot,stage=select_armed");
        log.flush(storage);
    }
    #[cfg(feature = "framebuffer-snapshot")]
    let mut snapshot_trace_loop_entered = false;
    psp::dprintln!(
        "RUSTCRAFT_INTERACTIVE_READY chunks={} sections={} vertices={} log={}",
        world.chunks.resident_chunk_count(),
        world.chunks.section_count(),
        world.vertex_count(),
        LOG_PATH
    );

    while !exit_requested {
        let events = lifecycle.poll_events()?;
        #[cfg(feature = "framebuffer-snapshot")]
        if !snapshot_trace_loop_entered {
            log.line(storage, "framebuffer_snapshot,stage=loop_entered");
            log.flush(storage);
            snapshot_trace_loop_entered = true;
        }
        if events.contains(LifecycleEvents::SUSPENDED) {
            log.line(storage, "lifecycle,suspended=true");
            log.flush(storage);
            controller.reset_after_suspend();
            action_stream.clear();
            button_state.reset();
            previous_gameplay_buttons = [false; 4];
            start_held_since = None;
        }
        if events.contains(LifecycleEvents::RESUMED) {
            let resumed = clock.now_micros()?;
            tick_clock.resync_after_suspend(resumed);
            stats.window_started = resumed;
            stats.frames_in_window = 0;
            stats.ticks_in_window = 0;
            last_frame_started = resumed;
            log.line(
                storage,
                "lifecycle,resumed=true,tick_clock_resynchronized=true",
            );
        }
        if events.contains(LifecycleEvents::EXIT_REQUESTED) {
            log.line(storage, "lifecycle,home_exit_requested=true");
            log.flush(storage);
            break;
        }

        let input_state = input.sample()?;
        let now = clock.now_micros()?;
        if input_state.pressed != Buttons::NONE || input_state.released != Buttons::NONE {
            stats.input_edges = stats.input_edges.saturating_add(1);
            log.line(
                storage,
                format_args!(
                    "input,us={},held=0x{:03x},pressed=0x{:03x},released=0x{:03x},analog_x={},analog_y={}",
                    now,
                    input_state.held.bits(),
                    input_state.pressed.bits(),
                    input_state.released.bits(),
                    input_state.analog_x,
                    input_state.analog_y
                ),
            );
        }
        #[cfg(feature = "framebuffer-snapshot")]
        let mut mapped = controller.update(input_state, now);
        #[cfg(not(feature = "framebuffer-snapshot"))]
        let mapped = controller.update(input_state, now);
        #[cfg(feature = "framebuffer-snapshot")]
        if mapped.quick_actions_requested && input_state.pressed.contains(Buttons::SELECT) {
            log.line(
                storage,
                format_args!(
                    "framebuffer_snapshot,stage=before_select_render,yaw_units={},pitch_units={}",
                    player.yaw_units(),
                    player.pitch_units()
                ),
            );
            log.flush(storage);
            let audit =
                renderer.capture_current_framebuffer_snapshot(savedata_path!("FRAMEBUFFER.RAW"))?;
            mapped.quick_actions_requested = false;
            log.line(
                storage,
                format_args!(
                    "framebuffer_audit,expected_offset={},actual_offset={},draw_offset={},stride_pixels={},format={:?},command_list_bytes={},matches_expected={}",
                    audit.expected_display_offset,
                    audit.actual_display_offset,
                    audit.draw_offset,
                    audit.buffer_width_pixels,
                    audit.pixel_format,
                    audit.last_command_list_bytes,
                    audit.expected_display_offset == audit.actual_display_offset
                ),
            );
            log.flush(storage);
            log.line(
                storage,
                "framebuffer_snapshot,stage=previous_display_captured",
            );
            log.flush(storage);
        }
        if mapped.pause_requested {
            pause_open = true;
            quick_actions_open = false;
            controller.switch_context(InputContext::PauseMenu, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
        } else if mapped.quick_actions_requested {
            quick_actions_open = true;
            pause_open = false;
            controller.switch_context(InputContext::QuickActions, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
        } else if quick_actions_open && mapped.menu_confirm {
            show_diagnostics = !show_diagnostics;
            quick_actions_open = false;
            controller.switch_context(InputContext::Gameplay, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
        } else if quick_actions_open && mapped.menu_back {
            quick_actions_open = false;
            controller.switch_context(InputContext::Gameplay, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
        } else if pause_open && (mapped.menu_confirm || mapped.menu_back) {
            pause_open = false;
            controller.switch_context(InputContext::Gameplay, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
        }

        if inventory_open && mapped.menu_back && !mapped.inventory_toggle {
            creative_inventory.commit_hotbar_selection(&mut hotbar);
            inventory_open = false;
            controller.switch_context(InputContext::Gameplay, input_state.held);
            tick_clock.resync_after_suspend(now);
            update_hud = true;
            log.line(storage, "inventory_close,source=circle");
        } else if mapped.inventory_toggle && !pause_open && !quick_actions_open {
            if inventory_open {
                creative_inventory.commit_hotbar_selection(&mut hotbar);
            }
            inventory_open = !inventory_open;
            inventory_trace_pending = inventory_open;
            controller.switch_context(
                if inventory_open {
                    InputContext::PlayerInventory
                } else {
                    InputContext::Gameplay
                },
                input_state.held,
            );
            tick_clock.resync_after_suspend(now);
            update_hud = true;
            let (carried_state, carried_count) = creative_inventory
                .carried_stack()
                .map(|stack| (stack.item_kind().legacy_fields().0, stack.count()))
                .unwrap_or((0, 0));
            let hotbar_slot = hotbar.selected_slot();
            let (hotbar_state, hotbar_count) = hotbar.slots()[usize::from(hotbar_slot)]
                .map(|stack| (stack.item_kind().legacy_fields().0, stack.count()))
                .unwrap_or((0, 0));
            log.line(
                storage,
                format_args!(
                    "inventory_toggle,applied=true,open={inventory_open},selection={:?},tab={:?},scroll_row={},hotbar_slot={hotbar_slot},hotbar_state={hotbar_state},hotbar_count={hotbar_count},carried_state={carried_state},carried_count={carried_count}",
                    creative_inventory.selection(),
                    creative_inventory.tab(),
                    creative_inventory.scroll_row()
                ),
            );
            log.flush(storage);
        }

        if inventory_open {
            let mut horizontal = i8::from(input_state.pressed.contains(Buttons::RIGHT))
                - i8::from(input_state.pressed.contains(Buttons::LEFT));
            let mut vertical = i8::from(input_state.pressed.contains(Buttons::DOWN))
                - i8::from(input_state.pressed.contains(Buttons::UP));
            if horizontal == 0 && vertical == 0 && now >= inventory_repeat_at {
                horizontal = if mapped.cursor_x > 48 {
                    1
                } else if mapped.cursor_x < -48 {
                    -1
                } else {
                    0
                };
                vertical = if mapped.cursor_y > 48 {
                    1
                } else if mapped.cursor_y < -48 {
                    -1
                } else {
                    0
                };
                if horizontal != 0 || vertical != 0 {
                    inventory_repeat_at = now.saturating_add(140_000);
                }
            } else if horizontal != 0 || vertical != 0 {
                inventory_repeat_at = now.saturating_add(140_000);
            }
            if horizontal != 0 || vertical != 0 {
                let previous_inventory = creative_inventory;
                creative_inventory.move_cursor(horizontal, vertical);
                inventory_widget_invalidation
                    .mark_navigation_changed(previous_inventory, creative_inventory);
                update_hud |= previous_inventory.tab() != creative_inventory.tab()
                    || previous_inventory.scroll_row() != creative_inventory.scroll_row();
                log.line(
                    storage,
                    format_args!(
                        "inventory_navigate,selection={:?},tab={:?},scroll_row={}",
                        creative_inventory.selection(),
                        creative_inventory.tab(),
                        creative_inventory.scroll_row()
                    ),
                );
            }
            if mapped.inventory_pick_one {
                inventory_trace_pending = true;
                let previous_carried = creative_inventory.carried_stack();
                let previous_hotbar = hotbar;
                let result = creative_inventory.click_cross(&mut hotbar);
                if result == CreativeInventoryAction::Changed {
                    update_hud |= previous_carried != creative_inventory.carried_stack();
                    if hotbar != previous_hotbar {
                        inventory_widget_invalidation.mark_icons_dirty();
                    }
                }
                log_inventory_action(storage, log, "one_item", result, &creative_inventory);
            }
            if mapped.inventory_pick_stack {
                inventory_trace_pending = true;
                let previous_carried = creative_inventory.carried_stack();
                let previous_hotbar = hotbar;
                let result = creative_inventory.click_left(&mut hotbar);
                if result == CreativeInventoryAction::Changed {
                    update_hud |= previous_carried != creative_inventory.carried_stack();
                    if hotbar != previous_hotbar {
                        inventory_widget_invalidation.mark_icons_dirty();
                    }
                }
                log_inventory_action(storage, log, "stack", result, &creative_inventory);
            }
            if mapped.inventory_split_stack {
                inventory_trace_pending = true;
                let previous_carried = creative_inventory.carried_stack();
                let previous_hotbar = hotbar;
                let result = creative_inventory.click_right(&mut hotbar);
                if result == CreativeInventoryAction::Changed {
                    update_hud |= previous_carried != creative_inventory.carried_stack();
                    if hotbar != previous_hotbar {
                        inventory_widget_invalidation.mark_icons_dirty();
                    }
                }
                log_inventory_action(
                    storage,
                    log,
                    "split_or_deposit_one",
                    result,
                    &creative_inventory,
                );
            }
            if mapped.inventory_quick_transfer {
                inventory_trace_pending = true;
                let previous_carried = creative_inventory.carried_stack();
                let previous_hotbar = hotbar;
                let result = creative_inventory.quick_transfer(&mut hotbar);
                if result == CreativeInventoryAction::Changed {
                    update_hud |= previous_carried != creative_inventory.carried_stack();
                    if hotbar != previous_hotbar {
                        inventory_widget_invalidation.mark_icons_dirty();
                    }
                }
                log_inventory_action(storage, log, "quick_transfer", result, &creative_inventory);
            }
        }

        let mut streaming = world.advance_streaming(
            storage,
            log,
            &mut heap,
            &mut renderer,
            texture,
            player.position(),
            tick_clock.tick_index(),
        )?;
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=streaming_complete");
        }
        if let Some(event) = streaming.event {
            match event {
                StreamEvent::Loaded { position, source } => match source {
                    StreamChunkSource::Anvil => log.line(
                        storage,
                        format_args!(
                            "stream,loaded=true,source=anvil,x={},z={}",
                            position.x, position.z
                        ),
                    ),
                    StreamChunkSource::Generated => {
                        if let Some(seed) = world.generated_seed {
                            log.line(
                                storage,
                                format_args!(
                                    "stream,loaded=true,source=generated,seed={seed},x={},z={}",
                                    position.x, position.z
                                ),
                            );
                        } else {
                            log.line(
                                storage,
                                format_args!(
                                    "stream,loaded=true,source=generated,x={},z={}",
                                    position.x, position.z
                                ),
                            );
                        }
                    }
                },
                StreamEvent::Committed { center, upload } => {
                    // The streaming transition installs meshes built from the
                    // latest store contents, so queued edits are already represented.
                    dirty_mesh_sections.clear();
                    world.pending_mesh_build = None;
                    update_hud = true;
                    log.line(
                        storage,
                        format_args!(
                            "stream,committed=true,center_x={},center_z={},advance_us={},chunk_precommit_us={},chunk_save_us={},light_wait_frames={},mesh_preflight_us={},mesh_replace_us={},mesh_release_us={},mesh_build_us={},vertex_convert_us={},renderer_upload_us={},chunk_eviction_us={},rebuilt_chunks={},reused_meshes={},mesh_count={},mesh_vertices={}",
                            center.x,
                            center.z,
                            upload.advance_us,
                            upload.precommit_us,
                            upload.chunk_save_us,
                            upload.precommit_light_wait_frames,
                            upload.preflight_us,
                            upload.elapsed_us,
                            upload.release_us,
                            upload.geometry_build_us,
                            upload.vertex_convert_us,
                            upload.renderer_upload_us,
                            upload.eviction_us,
                            upload.rebuilt_chunk_count,
                            upload.reused_mesh_count,
                            upload.mesh_count,
                            upload.vertex_count
                        ),
                    );
                    #[cfg(feature = "mesh-profile")]
                    log.line(
                        storage,
                        format_args!(
                            "mesh_profile,interval=32,clock_call_overhead_us={},block_calls={},block_samples={},block_sampled_us={},block_raw_sampled_us={},shape_calls={},shape_samples={},shape_sampled_us={},shape_raw_sampled_us={},ao_calls={},ao_samples={},ao_sampled_us={},ao_raw_sampled_us={},emission_calls={},emission_samples={},emission_sampled_us={},emission_raw_sampled_us={},emitted_vertices={}",
                            upload.profile.timer_call_overhead_us.unwrap_or(0),
                            upload.profile.block_lookup_calls,
                            upload.profile.block_lookup_samples,
                            upload.profile.block_lookup_sampled_us,
                            upload.profile.block_lookup_raw_sampled_us,
                            upload.profile.shape_classification_calls,
                            upload.profile.shape_classification_samples,
                            upload.profile.shape_classification_sampled_us,
                            upload.profile.shape_classification_raw_sampled_us,
                            upload.profile.ao_sample_calls,
                            upload.profile.ao_sample_samples,
                            upload.profile.ao_sampled_us,
                            upload.profile.ao_raw_sampled_us,
                            upload.profile.vertex_emission_calls,
                            upload.profile.vertex_emission_samples,
                            upload.profile.vertex_emission_sampled_us,
                            upload.profile.vertex_emission_raw_sampled_us,
                            upload.profile.emitted_vertices,
                        ),
                    );
                }
                StreamEvent::Failed(position, failure) => {
                    update_hud = true;
                    log.line(
                        storage,
                        format_args!(
                            "stream,blocked=true,x={},z={},reason={failure:?}",
                            position.x, position.z
                        ),
                    );
                }
            }
        }

        if pause_open || quick_actions_open || inventory_open {
            action_stream.clear();
            button_state.reset();
            previous_gameplay_buttons = [false; 4];
        } else {
            enqueue_gameplay_button_changes(
                &mut action_stream,
                &mut previous_gameplay_buttons,
                [
                    mapped.jump_held,
                    mapped.sneak_held,
                    mapped.attack_held,
                    mapped.use_held,
                ],
                mapped.sprint_requested,
                tick_clock.tick_index(),
            )?;
        }

        if input_state.held.contains(Buttons::START) {
            let started = *start_held_since.get_or_insert(now);
            if now.saturating_sub(started) >= 1_000_000 {
                exit_requested = true;
            }
        } else {
            start_held_since = None;
        }
        if mapped.hotbar_changed {
            hotbar
                .select(mapped.hotbar_slot)
                .map_err(|_| invalid_error(Operation::Input))?;
            update_hud = true;
            let selected = hotbar
                .selected_stack()
                .ok_or_else(|| invalid_error(Operation::Input))?;
            log.line(
                storage,
                format_args!(
                    "hotbar_selected,slot={},state={},count={}",
                    mapped.hotbar_slot + 1,
                    selected.item_kind().legacy_fields().0,
                    selected.count()
                ),
            );
        }
        if (mapped.drop_one || mapped.drop_stack)
            && !inventory_open
            && !pause_open
            && !quick_actions_open
        {
            let selected = hotbar.selected_stack();
            let player_position = player.position();
            let direction = player.look_direction();
            let drop_position = DVec3::new(
                player_position.x,
                player_position.y - 0.3,
                player_position.z,
            );
            let drop_velocity = DVec3::new(
                direction.x * 0.3,
                direction.y * 0.3 + 0.1,
                direction.z * 0.3,
            );
            let drop_result = if mapped.drop_one {
                dropped_items.drop_selected_one(
                    &mut hotbar,
                    drop_position,
                    drop_velocity,
                    PLAYER_DROP_PICKUP_DELAY_TICKS,
                )
            } else {
                dropped_items.drop_selected_stack(
                    &mut hotbar,
                    drop_position,
                    drop_velocity,
                    PLAYER_DROP_PICKUP_DELAY_TICKS,
                )
            };
            match drop_result {
                Ok(true) => {
                    let stack = selected.ok_or_else(|| invalid_error(Operation::Input))?;
                    let count = if mapped.drop_one { 1 } else { stack.count() };
                    dropped_item_mesh_dirty = true;
                    update_hud = true;
                    log.line(
                        storage,
                        format_args!(
                            "item_dropped,kind={},state={},count={},x_milli={},y_milli={},z_milli={}",
                            if mapped.drop_one { "one" } else { "stack" },
                            stack.item_kind().legacy_fields().0,
                            count,
                            (drop_position.x * 1000.0) as i64,
                            (drop_position.y * 1000.0) as i64,
                            (drop_position.z * 1000.0) as i64
                        ),
                    );
                }
                Ok(false) => log.line(storage, "item_drop_rejected,reason=selected_slot_empty"),
                Err(DroppedItemError::Capacity) => {
                    log.line(storage, "item_drop_rejected,reason=world_entity_pool_full")
                }
                Err(_) => return Err(invalid_error(Operation::Input)),
            }
        }
        let tick_progress = if pause_open || quick_actions_open || inventory_open {
            tick_clock.resync_after_suspend(now);
            rustcraft_core::TickProgress {
                first_tick: None,
                executed_ticks: 0,
                backlog_micros: 0,
            }
        } else {
            tick_clock.advance_to(now, 4).map_err(tick_clock_error)?
        };
        let mut block_light_edit_requires_rebuild = false;
        let mut skip_unlit_block_light_edit = false;
        stats.ticks_in_window = stats
            .ticks_in_window
            .saturating_add(tick_progress.executed_ticks);
        for tick_offset in 0..tick_progress.executed_ticks {
            let tick = tick_progress
                .first_tick
                .and_then(|first| first.checked_add(u64::from(tick_offset)))
                .ok_or_else(|| invalid_error(Operation::Clock))?;
            if !pause_open && let Some(session) = generated_session.as_mut() {
                session.world_time.tick();
                session
                    .world_weather
                    .tick(true, &mut session.world_random)
                    .map_err(|_| invalid_error(Operation::Clock))?;
                world.update_lightmap_for_time(
                    session.world_time.day_time(),
                    session.world_weather,
                    &mut dirty_mesh_sections,
                )?;
            }
            if pause_open || quick_actions_open || inventory_open {
                continue;
            }
            if let Some(bundle) = liquid_animation_bundle.as_ref() {
                for (animation_index, animation) in [
                    LiquidTextureAnimation::WaterStill,
                    LiquidTextureAnimation::WaterFlow,
                    LiquidTextureAnimation::LavaStill,
                    LiquidTextureAnimation::LavaFlow,
                ]
                .into_iter()
                .enumerate()
                {
                    let frame = animation.frame_at_tick(tick);
                    if liquid_animation_frames[animation_index] == frame {
                        continue;
                    }
                    let frame_index = animation
                        .bundle_frame_offset()
                        .checked_add(usize::from(frame))
                        .ok_or_else(|| invalid_error(Operation::Render))?;
                    let source_start = LiquidTextureAnimation::BUNDLE_HEADER_BYTES
                        .checked_add(
                            frame_index
                                .checked_mul(LiquidTextureAnimation::FRAME_BYTES)
                                .ok_or_else(|| invalid_error(Operation::Render))?,
                        )
                        .ok_or_else(|| invalid_error(Operation::Render))?;
                    let source_end = source_start
                        .checked_add(LiquidTextureAnimation::FRAME_BYTES)
                        .ok_or_else(|| invalid_error(Operation::Render))?;
                    let pixels = bundle
                        .0
                        .get(source_start..source_end)
                        .ok_or_else(|| invalid_error(Operation::Render))?;
                    let tile = animation.atlas_tile() as usize;
                    let region = TextureRegionData::new(
                        ((tile % 16) * usize::from(LiquidTextureAnimation::FRAME_WIDTH)) as u16,
                        ((tile / 16) * usize::from(LiquidTextureAnimation::FRAME_HEIGHT)) as u16,
                        LiquidTextureAnimation::FRAME_WIDTH,
                        LiquidTextureAnimation::FRAME_HEIGHT,
                        TextureFormat::Rgba8888,
                        pixels,
                    )?;
                    renderer.update_texture_region(texture, region)?;
                    liquid_animation_frames[animation_index] = frame;
                }
            }
            button_state.begin_tick();
            while let Some(event) = action_stream.pop_due(tick) {
                button_state
                    .apply(event.action)
                    .map_err(button_input_error)?;
            }
            let player_input = PlayerInput::new(
                if streaming.transitioning {
                    0
                } else {
                    mapped.move_forward
                },
                if streaming.transitioning {
                    0
                } else {
                    mapped.move_strafe
                },
                mapped.look_yaw_per_tick,
                mapped.look_pitch_per_tick,
            )
            .with_jump(button_state.jump_requested())
            .with_sneak(button_state.sneak_held())
            .with_sprint_request(button_state.sprint_requested());
            if player_input.sprint_requested {
                log.line(
                    storage,
                    format_args!(
                        "input_action,tick={tick},action=sprint_request,applied=false,reason=sprint_physics_not_implemented"
                    ),
                );
            }

            let query = player
                .swept_movement_collision_bounds(player_input)
                .map_err(player_error)?;
            let count = match ChunkBackedDebugScene::collision_shapes_in_chunk_store(
                &world.chunks,
                query,
                &mut collision_buffer,
            ) {
                Ok(count) => count,
                Err(CollisionQueryError::Unloaded) => {
                    let player_chunk = player_chunk(player.position())?;
                    if world.streaming_transition.target_center().is_none() {
                        let committed_center = world.streaming_transition.committed_center();
                        let center =
                            ChunkWindow::next_center_for_preload(committed_center, player_chunk);
                        world.streaming_transition.begin(center);
                    }
                    streaming.transitioning = true;
                    update_hud = true;
                    log.line(
                        storage,
                        format_args!(
                            "stream,preload=true,player_x={},player_z={}",
                            player_chunk.x, player_chunk.z
                        ),
                    );
                    continue;
                }
                Err(error) => return Err(collision_error(error)),
            };
            let was_flying = player.is_flying();
            player
                .tick_with_movement_physics(player_input, &collision_buffer[..count])
                .map_err(player_error)?;
            if player.is_flying() != was_flying {
                log.line(
                    storage,
                    format_args!("player_flight,tick={tick},enabled={}", player.is_flying()),
                );
            }

            let interaction_edge_count = button_state.interaction_edge_count();
            let mut attack_edges = 0;
            let mut use_edges = 0;
            for edge_index in 0..interaction_edge_count {
                match button_state.interaction_edge(edge_index) {
                    Some(PlayerActionEdge::Attack) => attack_edges += 1,
                    Some(PlayerActionEdge::Use) => use_edges += 1,
                    None => return Err(invalid_error(Operation::Input)),
                }
            }
            let conflicting_interactions = attack_edges != 0 && use_edges != 0;
            if conflicting_interactions {
                stats.interaction_rejects = stats.interaction_rejects.saturating_add(1);
                log.line(
                    storage,
                    format_args!("interaction_rejected,tick={tick},reason=conflicting_buttons"),
                );
            }
            let actions_to_resolve = if conflicting_interactions || interaction_edge_count == 0 {
                1
            } else {
                interaction_edge_count
            };
            for edge_index in 0..actions_to_resolve {
                let edge = if conflicting_interactions {
                    None
                } else if interaction_edge_count == 0 {
                    None
                } else {
                    button_state.interaction_edge(edge_index)
                };
                let action = PlayerInteractionInput {
                    attack_pressed: edge == Some(PlayerActionEdge::Attack),
                    use_pressed: edge == Some(PlayerActionEdge::Use),
                };
                let stop_on_liquid = edge == Some(PlayerActionEdge::Use)
                    && matches!(
                        hotbar.selected_stack().map(ItemStack::item_kind),
                        Some(ItemKind::Bucket(BucketKind::Empty))
                    );
                let interaction = player_interaction_tick_with_stop_on_liquid(
                    &world.chunks,
                    &player,
                    action,
                    SURVIVAL_BLOCK_REACH,
                    stop_on_liquid,
                );
                match interaction {
                    Ok(resolved) => {
                        target = resolved.target;
                        match resolved.action {
                            PlayerInteractionAction::Attack(hit) => {
                                let previous_properties =
                                    legacy_152_block_light_properties(hit.state.legacy_id().raw());
                                let previous_emission = previous_properties
                                    .map_or(0, |properties| properties.light_emission);
                                let skylight_changed = previous_properties
                                    .is_none_or(|properties| properties.light_opacity != 0);
                                let edit_started = clock.now_micros()?;
                                match prepare_break_chunk_block(&world.chunks, hit) {
                                    Ok(edit) => match world.commit_block_change_with_fluids(
                                        edit,
                                        tick,
                                        &mut dirty_mesh_sections,
                                    ) {
                                        Ok(Some(mesh_preempted)) => {
                                        if skylight_changed {
                                            world.queue_skylight_rebuild(hit.block.chunk())?;
                                        }
                                        let adjacent_light =
                                            world.block_light_at_or_adjacent_to_edit(hit.block)?;
                                        if block_edit_may_change_block_light(
                                            previous_emission,
                                            0,
                                            adjacent_light,
                                        ) {
                                            block_light_edit_requires_rebuild = true;
                                        } else {
                                            skip_unlit_block_light_edit = true;
                                        }
                                        update_hud = true;
                                        let elapsed_us =
                                            clock.now_micros()?.saturating_sub(edit_started);
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_broken,tick={tick},x={},y={},z={},mesh_pending={},mesh_preempted={mesh_preempted},elapsed_us={elapsed_us}",
                                                hit.block.x,
                                                hit.block.y,
                                                hit.block.z,
                                                dirty_mesh_sections.len()
                                            ),
                                        );
                                        }
                                        Ok(None) => {
                                            stats.interaction_rejects =
                                                stats.interaction_rejects.saturating_add(1);
                                            log.line(
                                                storage,
                                                format_args!(
                                                    "block_break_rejected,tick={tick},reason=fluid_queue_full"
                                                ),
                                            );
                                        }
                                        Err(error) => return Err(error),
                                    }
                                    Err(error) => {
                                        stats.interaction_rejects =
                                            stats.interaction_rejects.saturating_add(1);
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_break_rejected,tick={tick},error={error:?}"
                                            ),
                                        );
                                    }
                                }
                            }
                            PlayerInteractionAction::Use(hit) => {
                                let selected = hotbar
                                    .selected_stack()
                                    .ok_or_else(|| invalid_error(Operation::Input))?;
                                if let ItemKind::Bucket(bucket) = selected.item_kind() {
                                    let edit_started = clock.now_micros()?;
                                    match prepare_creative_bucket_action(
                                        &world.chunks,
                                        hit,
                                        bucket,
                                    ) {
                                        Ok(prepared) => {
                                            debug_assert_eq!(
                                                prepared.held_bucket_after,
                                                bucket,
                                                "Creative bucket use must preserve its selected item"
                                            );
                                            match world.commit_block_change_with_fluids(
                                                prepared.edit,
                                                tick,
                                                &mut dirty_mesh_sections,
                                            ) {
                                                Ok(Some(mesh_preempted)) => {
                                                    let position = prepared.edit.position;
                                                    let previous_properties =
                                                        legacy_152_block_light_properties(
                                                            hit.state.legacy_id().raw(),
                                                        );
                                                    let new_properties =
                                                        legacy_152_block_light_properties(
                                                            prepared.edit.state.legacy_id().raw(),
                                                        );
                                                    let previous_emission = previous_properties
                                                        .map_or(0, |properties| {
                                                            properties.light_emission
                                                        });
                                                    let new_emission = new_properties.map_or(
                                                        0,
                                                        |properties| properties.light_emission,
                                                    );
                                                    if previous_properties.is_none_or(|properties| {
                                                        properties.light_opacity != 0
                                                    }) || new_properties.is_none_or(|properties| {
                                                        properties.light_opacity != 0
                                                    }) {
                                                        world.queue_skylight_rebuild(
                                                            position.chunk(),
                                                        )?;
                                                    }
                                                    let adjacent_light = world
                                                        .block_light_at_or_adjacent_to_edit(position)?;
                                                    if block_edit_may_change_block_light(
                                                        previous_emission,
                                                        new_emission,
                                                        adjacent_light,
                                                    ) {
                                                        block_light_edit_requires_rebuild = true;
                                                    } else {
                                                        skip_unlit_block_light_edit = true;
                                                    }
                                                    update_hud = true;
                                                    let elapsed_us = clock
                                                        .now_micros()?
                                                        .saturating_sub(edit_started);
                                                    log.line(
                                                        storage,
                                                        format_args!(
                                                            "bucket_used,tick={tick},action={:?},held_id={},x={},y={},z={},mesh_pending={},mesh_preempted={mesh_preempted},elapsed_us={elapsed_us}",
                                                            prepared.action,
                                                            selected.item_kind().legacy_fields().0,
                                                            position.x,
                                                            position.y,
                                                            position.z,
                                                            dirty_mesh_sections.len()
                                                        ),
                                                    );
                                                }
                                                Ok(None) => {
                                                    stats.interaction_rejects = stats
                                                        .interaction_rejects
                                                        .saturating_add(1);
                                                    log.line(
                                                        storage,
                                                        format_args!(
                                                            "bucket_use_rejected,tick={tick},reason=fluid_queue_full"
                                                        ),
                                                    );
                                                }
                                                Err(error) => return Err(error),
                                            }
                                        }
                                        Err(error) => {
                                            stats.interaction_rejects = stats
                                                .interaction_rejects
                                                .saturating_add(1);
                                            log.line(
                                                storage,
                                                format_args!(
                                                    "bucket_use_rejected,tick={tick},error={error:?}"
                                                ),
                                            );
                                        }
                                    }
                                    continue;
                                }
                                let Some(selected_block_state) = selected.block_state() else {
                                    stats.interaction_rejects =
                                        stats.interaction_rejects.saturating_add(1);
                                    log.line(
                                        storage,
                                        format_args!(
                                            "item_use_rejected,tick={tick},id={}",
                                            selected.item_kind().legacy_fields().0
                                        ),
                                    );
                                    continue;
                                };
                                let edit_started = clock.now_micros()?;
                                match prepare_place_chunk_block(
                                    &world.chunks,
                                    hit,
                                    selected_block_state,
                                ) {
                                    Ok(edit) => match world.commit_block_change_with_fluids(
                                        edit,
                                        tick,
                                        &mut dirty_mesh_sections,
                                    ) {
                                        Ok(Some(mesh_preempted)) => {
                                        let position = edit.position;
                                        let new_properties = legacy_152_block_light_properties(
                                            edit.state.legacy_id().raw(),
                                        );
                                        let new_emission = new_properties
                                            .map_or(0, |properties| properties.light_emission);
                                        if new_properties
                                            .is_none_or(|properties| properties.light_opacity != 0)
                                        {
                                            world.queue_skylight_rebuild(position.chunk())?;
                                        }
                                        let adjacent_light =
                                            world.block_light_at_or_adjacent_to_edit(position)?;
                                        if block_edit_may_change_block_light(
                                            0,
                                            new_emission,
                                            adjacent_light,
                                        ) {
                                            block_light_edit_requires_rebuild = true;
                                        } else {
                                            skip_unlit_block_light_edit = true;
                                        }
                                        update_hud = true;
                                        let elapsed_us =
                                            clock.now_micros()?.saturating_sub(edit_started);
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_placed,tick={tick},state={},count={},x={},y={},z={},mesh_pending={},mesh_preempted={mesh_preempted},elapsed_us={elapsed_us}",
                                                selected_block_state.raw(),
                                                selected.count(),
                                                position.x,
                                                position.y,
                                                position.z,
                                                dirty_mesh_sections.len()
                                            ),
                                        );
                                        }
                                        Ok(None) => {
                                            stats.interaction_rejects =
                                                stats.interaction_rejects.saturating_add(1);
                                            log.line(
                                                storage,
                                                format_args!(
                                                    "block_place_rejected,tick={tick},reason=fluid_queue_full"
                                                ),
                                            );
                                        }
                                        Err(error) => return Err(error),
                                    }
                                    Err(error) => {
                                        stats.interaction_rejects =
                                            stats.interaction_rejects.saturating_add(1);
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_place_rejected,tick={tick},error={error:?}"
                                            ),
                                        );
                                    }
                                }
                            }
                            PlayerInteractionAction::None => {}
                        }
                    }
                    Err(error) => {
                        target = None;
                        if action.attack_pressed || action.use_pressed {
                            stats.interaction_rejects = stats.interaction_rejects.saturating_add(1);
                            log.line(
                                storage,
                                format_args!("interaction_rejected,tick={tick},error={error:?}"),
                            );
                        }
                    }
                }
            }
            if let Some(session) = generated_session.as_mut() {
                if world.advance_fluid_tick(
                    tick,
                    &mut session.world_random,
                    &mut dirty_mesh_sections,
                )? {
                    block_light_edit_requires_rebuild = true;
                    skip_unlit_block_light_edit = false;
                }
            }
            for item_index in 0..DROPPED_ITEM_CAPACITY {
                let Some(bounds) = dropped_items
                    .swept_bounds_for(item_index)
                    .map_err(dropped_item_error)?
                else {
                    continue;
                };
                let shape_count = match ChunkBackedDebugScene::collision_shapes_in_chunk_store(
                    &world.chunks,
                    bounds,
                    &mut collision_buffer,
                ) {
                    Ok(count) => count,
                    Err(CollisionQueryError::Unloaded) => continue,
                    Err(error) => return Err(collision_error(error)),
                };
                dropped_items
                    .tick_slot(item_index, &collision_buffer[..shape_count])
                    .map_err(dropped_item_error)?;
                dropped_item_mesh_dirty = true;
            }
            let picked_up = dropped_items.collect_near(player.position(), &mut hotbar);
            if picked_up > 0 {
                dropped_item_mesh_dirty = true;
                update_hud = true;
                inventory_widget_invalidation.mark_icons_dirty();
                log.line(
                    storage,
                    format_args!("items_picked_up,tick={tick},count={picked_up}"),
                );
            }
        }

        for _ in 0..LIGHT_REBUILD_REGIONS_PER_FRAME {
            let lighting_started = clock.now_micros()?;
            let Some(report) = world.rebuild_one_dirty_light_chunk(
                block_light_edit_requires_rebuild,
                skip_unlit_block_light_edit,
                LIGHT_REBUILD_WORK_PER_FRAME,
                lighting_started,
            ) else {
                break;
            };
            let frame_elapsed_us = clock.now_micros()?.saturating_sub(lighting_started);
            let elapsed_us = report.elapsed_us.unwrap_or(frame_elapsed_us);
            let light_mesh_queue = if report.result.is_ok() && !report.skipped_unlit_edit {
                world.queue_mesh_sections_for_light_changes(
                    &report.changed_sections,
                    report.changed_count,
                    &mut dirty_mesh_sections,
                )?
            } else {
                LightMeshQueueStats::default()
            };
            let mesh_pending_after_light = dirty_mesh_sections.len();
            match (report.skipped_unlit_edit, report.result) {
                (true, Ok(())) => log.line(
                    storage,
                    format_args!(
                        "lighting,rebuild=skipped_unlit_edit,x={},z={},dirty_mask=0x{:04x},elapsed_us={elapsed_us}",
                        report.position.x,
                        report.position.z,
                        report.dirty_sections
                    ),
                ),
                (false, Ok(())) => log.line(
                    storage,
                    format_args!(
                        "lighting,rebuild=complete,x={},z={},chunks_rebuilt={},skylight_requested={},dirty_mask=0x{:04x},dirty_sections_count={},changed_light_sections={},mesh_sections_affected={},mesh_sections_added={},mesh_pending={},operations={},elapsed_us={elapsed_us}",
                        report.position.x,
                        report.position.z,
                        report.chunks_rebuilt,
                        report.skylight_requested,
                        report.dirty_sections,
                        report.dirty_sections.count_ones(),
                        light_mesh_queue.changed_light_sections,
                        light_mesh_queue.dependent_mesh_sections,
                        light_mesh_queue.added_mesh_sections,
                        mesh_pending_after_light,
                        report.operations
                    ),
                ),
                (_, Err(error)) => log.line(
                    storage,
                    format_args!(
                        "lighting,rebuild=deferred,x={},z={},chunks_rebuilt={},skylight_requested={},dirty_mask=0x{:04x},operations={},elapsed_us={elapsed_us},error={error:?}",
                        report.position.x,
                        report.position.z,
                        report.chunks_rebuilt,
                        report.skylight_requested,
                        report.dirty_sections,
                        report.operations
                    ),
                ),
            }
        }
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=lighting_complete");
        }

        let accounted_before_sync = heap.current_bytes();
        sync_heap_usage(&world, renderer.memory_bytes() as u64, &mut heap)?;
        if heap.current_bytes() != accounted_before_sync {
            stats.observe_memory(memory_snapshot(&heap)?);
        }
        if !dirty_mesh_sections.is_empty() || world.mesh_refresh_pending() {
            let rebuild_started = clock.now_micros()?;
            let progress = world.refresh_dirty_mesh_sections(
                &mut renderer,
                texture,
                &mut dirty_mesh_sections,
                &mut clock,
            )?;
            if let Some(progress) = progress {
                let elapsed_us = clock.now_micros()?.saturating_sub(rebuild_started);
                log.line(
                    storage,
                    format_args!(
                        "block_edit_mesh,chunk_x={},chunk_z={},sections={},section_y={},layer_end={},complete={},restarted={},priority={},pending={},elapsed_us={elapsed_us}",
                        progress.chunk.x,
                        progress.chunk.z,
                        usize::from(progress.complete),
                        progress.section_y,
                        progress.layer_end,
                        progress.complete,
                        progress.restarted,
                        progress.priority,
                        progress.pending_sections
                    ),
                );
            }
        }
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=mesh_refresh_complete");
        }

        let player_view = player.view().map_err(player_error)?;
        let camera = Camera::new(
            62.0,
            480.0 / 272.0,
            0.1,
            64.0,
            player_view.eye,
            player_view.target,
            player_view.up,
        )?;
        let item_mesh_view = (player.yaw_units(), player_view.render_origin);
        if dropped_item_mesh_view != Some(item_mesh_view) {
            dropped_item_mesh_dirty = true;
            dropped_item_mesh_view = Some(item_mesh_view);
        }
        if dropped_item_mesh_dirty {
            build_dropped_item_vertices(
                &dropped_items,
                player.yaw_units(),
                player_view.render_origin,
                &mut dropped_item_vertices,
            )?;
            if dropped_item_vertices.is_empty() {
                if let Some(previous) = dropped_item_mesh.take() {
                    renderer.release_mesh(previous)?;
                }
            } else {
                let replacement = renderer.upload_mesh(MeshData::new(
                    &dropped_item_vertices,
                    Some(texture),
                    RenderPass::Cutout,
                )?)?;
                if let Some(previous) = dropped_item_mesh.replace(replacement) {
                    renderer.release_mesh(previous)?;
                }
            }
            dropped_item_mesh_dirty = false;
        }
        if update_hud {
            if inventory_trace_pending {
                log.line(storage, "inventory_trace,stage=hud_build_begin");
            }
            let hud = make_hud(
                show_diagnostics,
                quick_actions_open,
                pause_open,
                inventory_open,
                &creative_inventory,
                &hotbar,
                &stats,
                &player,
                &world,
                &input_state,
                tick_clock.tick_index(),
                renderer.edram_used_bytes(),
                renderer.edram_free_bytes(),
                heap.peak_bytes(),
                unsafe { psp::sys::scePowerGetCpuClockFrequencyInt() },
            )?;
            let hud_vertices = if inventory_open {
                build_inventory_hud_vertices(&hud)?
            } else {
                build_hud_vertices(&hud)?
            };
            renderer.release_mesh(hud_mesh)?;
            hud_mesh =
                renderer.upload_mesh(MeshData::new(&hud_vertices, None, RenderPass::Cutout)?)?;
            if !inventory_open {
                build_hotbar_bar_vertices(hotbar.selected_slot(), &mut hotbar_bar_vertices)?;
                renderer.release_mesh(hotbar_bar_mesh)?;
                hotbar_bar_mesh = renderer.upload_mesh(MeshData::new(
                    &hotbar_bar_vertices,
                    Some(hotbar_texture),
                    RenderPass::Translucent,
                )?)?;
                build_hotbar_icon_vertices(&hotbar, &mut hotbar_icon_vertices)?;
                if let Some(previous) = hotbar_icon_mesh.take() {
                    renderer.release_mesh(previous)?;
                }
                if !hotbar_icon_vertices.is_empty() {
                    hotbar_icon_mesh = Some(renderer.upload_mesh(MeshData::new(
                        &hotbar_icon_vertices,
                        Some(texture),
                        RenderPass::Translucent,
                    )?)?);
                }
            }
            last_hud_update = now;
            update_hud = false;
        }
        if inventory_widget_invalidation.needs_icons_refresh(inventory_open) {
            build_creative_inventory_icon_vertices(
                &creative_inventory,
                &hotbar,
                &mut inventory_icon_vertices,
            )?;
            if let Some(previous) = inventory_icon_mesh.take() {
                renderer.release_mesh(previous)?;
            }
            inventory_icon_mesh = Some(renderer.upload_mesh(MeshData::new(
                &inventory_icon_vertices,
                Some(texture),
                RenderPass::Translucent,
            )?)?);
            inventory_widget_invalidation.mark_icons_rendered();
        }
        if inventory_widget_invalidation.needs_tabs_refresh(inventory_open) {
            build_creative_inventory_tab_vertices(
                &inventory_tabs_raster_rectangles,
                &creative_inventory,
                &mut inventory_tabs_vertices,
            )?;
            if let Some(previous) = inventory_tabs_mesh.take() {
                renderer.release_mesh(previous)?;
            }
            inventory_tabs_mesh = Some(renderer.upload_mesh(MeshData::new(
                &inventory_tabs_vertices,
                None,
                RenderPass::Translucent,
            )?)?);
            inventory_widget_invalidation.mark_tabs_rendered();
        }
        if inventory_widget_invalidation.needs_cursor_refresh(inventory_open) {
            build_creative_inventory_cursor_vertices(
                creative_inventory.selection(),
                &creative_inventory,
                &mut inventory_cursor_vertices,
            )?;
            if let Some(previous) = inventory_cursor_mesh.take() {
                renderer.release_mesh(previous)?;
            }
            if inventory_cursor_vertices.is_empty() {
                inventory_cursor_mesh = None;
            } else {
                inventory_cursor_mesh = Some(renderer.upload_mesh(MeshData::new(
                    &inventory_cursor_vertices,
                    Some(hotbar_texture),
                    RenderPass::Translucent,
                )?)?);
            }
            inventory_widget_invalidation.mark_cursor_rendered();
        }
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=hud_upload_complete");
        }
        let hud_transform = hud_model(&player_view)?;
        renderer.begin_frame(&camera, rgba(119, 171, 221, 255))?;
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=begin_frame_complete");
        }
        let render_layer_mode = if cfg!(feature = "render-layer-diagnostic") {
            let mode = RenderLayerMode::at(
                now.saturating_sub(simulation_started),
                RENDER_LAYER_DIAGNOSTIC_PERIOD_MICROS,
            );
            if last_render_layer_mode != Some(mode) {
                log.line(
                    storage,
                    format_args!("render_layer_diagnostic,mode={}", mode.label()),
                );
                log.flush(storage);
                psp::dprintln!("RUSTCRAFT_RENDER_LAYER_DIAGNOSTIC mode={}", mode.label());
                last_render_layer_mode = Some(mode);
            }
            mode
        } else {
            RenderLayerMode::Combined
        };
        if render_layer_mode.draws_world() {
            let eye = [
                f64::from(player_view.render_origin.x) + f64::from(player_view.eye[0]),
                f64::from(player_view.render_origin.y) + f64::from(player_view.eye[1]),
                f64::from(player_view.render_origin.z) + f64::from(player_view.eye[2]),
            ];
            // Sections are blended far-to-near by their center; ordering of
            // translucent blocks inside each section remains a known limitation.
            world.meshes.sort_unstable_by(|left, right| {
                let pass_order = left.pass.cmp(&right.pass);
                if pass_order != core::cmp::Ordering::Equal {
                    return pass_order;
                }
                if left.pass != RenderPass::Translucent {
                    return core::cmp::Ordering::Equal;
                }
                squared_distance(right.sort_center, eye)
                    .total_cmp(&squared_distance(left.sort_center, eye))
            });
            #[cfg(any(
                feature = "glass-preview",
                feature = "glass-preview-empty",
                feature = "glass-preview-opaque"
            ))]
            if !render_stats_logged {
                log.render_diagnostic(storage, &renderer, "before_world_meshes");
            }
            for mesh in world
                .meshes
                .iter()
                .filter(|mesh| mesh.pass != RenderPass::Translucent)
            {
                draw_world_mesh(
                    &world.chunks,
                    &mut renderer,
                    mesh,
                    player_view.render_origin,
                )?;
            }
            #[cfg(any(
                feature = "glass-preview",
                feature = "glass-preview-empty",
                feature = "glass-preview-opaque"
            ))]
            if !render_stats_logged {
                log.render_diagnostic(storage, &renderer, "after_opaque_cutout");
            }
            if let Some(mesh) = dropped_item_mesh {
                renderer.draw_mesh(mesh, &Matrix4::identity())?;
            }
            if let Some(hit) = target {
                let origin = player_view.render_origin;
                let transform = Matrix4::translation(
                    (i64::from(hit.block.x) - i64::from(origin.x)) as f32,
                    (i64::from(hit.block.y) - i64::from(origin.y)) as f32,
                    (i64::from(hit.block.z) - i64::from(origin.z)) as f32,
                )?;
                renderer.draw_mesh(selection_mesh, &transform)?;
            }
            #[cfg(any(
                feature = "glass-preview",
                feature = "glass-preview-empty",
                feature = "glass-preview-opaque"
            ))]
            if !render_stats_logged {
                log.render_diagnostic(storage, &renderer, "before_world_translucent");
            }
            for mesh in world
                .meshes
                .iter()
                .filter(|mesh| mesh.pass == RenderPass::Translucent)
            {
                draw_world_mesh(
                    &world.chunks,
                    &mut renderer,
                    mesh,
                    player_view.render_origin,
                )?;
            }
            #[cfg(any(
                feature = "glass-preview",
                feature = "glass-preview-empty",
                feature = "glass-preview-opaque"
            ))]
            if !render_stats_logged {
                log.render_diagnostic(storage, &renderer, "after_world_translucent");
            }
        }
        if render_layer_mode.draws_ui() {
            renderer.begin_overlay_passes()?;
            if inventory_open {
                if inventory_trace_pending {
                    log.line(storage, "inventory_trace,stage=draw_begin");
                }
                renderer.draw_mesh(inventory_dim_mesh, &hud_transform)?;
                renderer.draw_mesh(inventory_panel_mesh, &hud_transform)?;
                if inventory_trace_pending {
                    log.line(storage, "inventory_trace,stage=panel_draw_complete");
                }
                if let Some(mesh) = inventory_tabs_mesh {
                    renderer.draw_mesh(mesh, &hud_transform)?;
                }
                if let Some(mesh) = inventory_icon_mesh {
                    renderer.draw_mesh(mesh, &hud_transform)?;
                }
                if inventory_trace_pending {
                    log.line(storage, "inventory_trace,stage=catalog_draw_complete");
                }
                if let Some(mesh) = inventory_cursor_mesh {
                    renderer.draw_mesh(mesh, &hud_transform)?;
                }
                // The inventory HUD contains the control legend; show it below
                // the panel while the regular gameplay HUD is hidden. The
                // panel and cursor use the translucent pass, so start a new
                // pass-order group before drawing this cutout HUD mesh.
                renderer.begin_overlay_passes()?;
                renderer.draw_mesh(hud_mesh, &hud_transform)?;
                if inventory_trace_pending {
                    log.line(storage, "inventory_trace,stage=overlay_draw_complete");
                }
            } else {
                renderer.draw_mesh(hud_mesh, &hud_transform)?;
                renderer.draw_mesh(hotbar_bar_mesh, &hud_transform)?;
                if let Some(mesh) = hotbar_icon_mesh {
                    renderer.draw_mesh(mesh, &hud_transform)?;
                }
            }
            #[cfg(any(
                feature = "glass-preview",
                feature = "glass-preview-empty",
                feature = "glass-preview-opaque"
            ))]
            if !render_stats_logged {
                log.render_diagnostic(storage, &renderer, "after_hud");
            }
        }

        let frame_started = last_frame_started;
        if inventory_trace_pending {
            log.line(storage, "inventory_trace,stage=submit_begin");
        }
        #[cfg(any(
            feature = "glass-preview",
            feature = "glass-preview-empty",
            feature = "glass-preview-opaque"
        ))]
        if !render_stats_logged {
            let (_, command_list_capacity, pass_draw_counts) = renderer.render_debug_stats();
            log.line(
                storage,
                format_args!(
                    "render_diag,stage=before_submit,capacity_bytes={command_list_capacity},opaque_draws={},cutout_draws={},translucent_draws={}",
                    pass_draw_counts[0],
                    pass_draw_counts[1],
                    pass_draw_counts[2]
                ),
            );
            log.flush(storage);
        }
        let submit_result = renderer.submit_frame();
        if inventory_trace_pending {
            match &submit_result {
                Ok(_) => log.line(storage, "inventory_trace,stage=submit_complete"),
                Err(error) => log.line(
                    storage,
                    format_args!(
                        "inventory_trace,stage=submit_error,operation={:?},kind={:?},code={}",
                        error.operation, error.kind, error.code
                    ),
                ),
            }
            // Action and stage records are buffered while the frame runs.
            // Persist them together after submit instead of synchronizing the
            // Memory Stick once per action and at every renderer step.
            flush_inventory_trace(storage, log);
        }
        #[cfg(any(
            feature = "glass-preview",
            feature = "glass-preview-empty",
            feature = "glass-preview-opaque"
        ))]
        if !render_stats_logged {
            let (command_list_bytes, command_list_capacity, pass_draw_counts) =
                renderer.render_debug_stats();
            log.line(
                storage,
                format_args!(
                    "render_diag,stage=after_submit,result={},command_list_bytes={command_list_bytes},capacity_bytes={command_list_capacity},opaque_draws={},cutout_draws={},translucent_draws={}",
                    if submit_result.is_ok() { "ok" } else { "error" },
                    pass_draw_counts[0],
                    pass_draw_counts[1],
                    pass_draw_counts[2]
                ),
            );
            log.flush(storage);
            render_stats_logged = true;
        }
        frame_metrics = submit_result?;
        inventory_trace_pending = false;
        let frame_end = clock.now_micros()?;
        stats.frame_micros = frame_end.saturating_sub(frame_started);
        last_frame_started = frame_end;
        stats.frames_in_window = stats.frames_in_window.saturating_add(1);

        if let Some(session) = generated_session.as_mut()
            && generated_autosave.due(frame_end)
        {
            let save_started = clock.now_micros()?;
            let save_result = save_generated_session(
                storage, &mut world, &mut heap, session, spawn, &player, &hotbar, log,
            );
            let elapsed_us = clock.now_micros()?.saturating_sub(save_started);
            match save_result {
                Ok(()) => log.line(
                    storage,
                    format_args!(
                        "autosave,success=true,tick={},seed={},elapsed_us={elapsed_us}",
                        tick_clock.tick_index(),
                        session.seed
                    ),
                ),
                Err(error) => log.line(
                    storage,
                    format_args!(
                        "autosave,success=false,tick={},seed={},elapsed_us={elapsed_us},operation={:?},kind={:?},code={}",
                        tick_clock.tick_index(),
                        session.seed,
                        error.operation,
                        error.kind,
                        error.code
                    ),
                ),
            }
            log.flush(storage);
        }

        if stats.update_window(frame_end)
            || frame_end.saturating_sub(last_hud_update) >= METRIC_INTERVAL_MICROS
        {
            stats.observe_memory(memory_snapshot(&heap)?);
            update_hud = true;
        }

        if frame_end.saturating_sub(stats.last_log) >= LOG_INTERVAL_MICROS {
            log.line(
                storage,
                format_args!(
                    "sample,us={},fps={},frame_us={},average_frame_us={},worst_frame_us={},tps={},tick={},yaw_units={},pitch_units={},x_milli={},y_milli={},z_milli={},free_ram={},largest_block={},tracked_heap={},tracked_peak={},edram_used={},edram_free={},chunks={},sections={},vertices={},triangles={},cpu_mhz={},held=0x{:03x},input_edges={},interaction_rejects={}",
                    frame_end,
                    stats.fps,
                    stats.frame_micros,
                    frame_metrics.average_frame_micros().unwrap_or(0),
                    frame_metrics.worst_frame_micros(),
                    stats.tps,
                    tick_clock.tick_index(),
                    player.yaw_units(),
                    player.pitch_units(),
                    (player.position().x * 1000.0) as i64,
                    (player.position().y * 1000.0) as i64,
                    (player.position().z * 1000.0) as i64,
                    stats.last_memory.free_user_ram,
                    stats.last_memory.largest_contiguous_user_ram,
                    heap.current_bytes(),
                    heap.peak_bytes(),
                    renderer.edram_used_bytes(),
                    renderer.edram_free_bytes(),
                    world.chunks.resident_chunk_count(),
                    world.chunks.section_count(),
                    world.vertex_count(),
                    world.vertex_count() / 3,
                    unsafe { psp::sys::scePowerGetCpuClockFrequencyInt() },
                    input_state.held.bits(),
                    stats.input_edges,
                    stats.interaction_rejects
                ),
            );
            stats.last_log = frame_end;
            log.flush(storage);
        }
        if input_state.held != previous_held {
            previous_held = input_state.held;
            update_hud = true;
        }
    }

    let snapshot = player.snapshot().map_err(player_error)?;
    if let Some(session) = generated_session.as_mut() {
        let reason = if exit_requested { "start_hold" } else { "home_exit" };
        log.line(storage, format_args!("shutdown_save,stage=begin,reason={reason}"));
        log.flush(storage);
        let save_started = clock.now_micros()?;
        if let Err(error) = save_generated_session(
            storage, &mut world, &mut heap, session, spawn, &player, &hotbar, log,
        ) {
            log.line(
                storage,
                format_args!(
                    "shutdown_save,stage=failed,elapsed_us={},operation={:?},kind={:?},code={}",
                    clock.now_micros()?.saturating_sub(save_started),
                    error.operation,
                    error.kind,
                    error.code
                ),
            );
            log.flush(storage);
            return Err(error);
        }
        let elapsed_us = clock.now_micros()?.saturating_sub(save_started);
        log.line(
            storage,
            format_args!("shutdown_save,stage=complete,elapsed_us={elapsed_us}"),
        );
        log.line(
            storage,
            format_args!(
                "world_metadata,saved=true,seed={},reason=clean_exit",
                session.seed
            ),
        );
    }
    log.line(
        storage,
        format_args!(
            "final,tick={},x_milli={},y_milli={},z_milli={},frames={},tps={},clean_exit=true",
            tick_clock.tick_index(),
            (snapshot.position.x * 1000.0) as i64,
            (snapshot.position.y * 1000.0) as i64,
            (snapshot.position.z * 1000.0) as i64,
            frame_metrics.frame_count(),
            stats.tps
        ),
    );
    log.line(
        storage,
        format_args!(
            "memory_summary,initial_free={},minimum_free={},initial_largest={},minimum_largest={},tracked_peak={}",
            stats.startup_memory.free_user_ram,
            stats.lowest_free_ram,
            stats.startup_memory.largest_contiguous_user_ram,
            stats.lowest_largest_block,
            heap.peak_bytes()
        ),
    );
    log.flush(storage);
    Ok(())
}

fn log_inventory_action(
    storage: &mut PspStorage,
    log: &mut SessionLog,
    action: &str,
    result: CreativeInventoryAction,
    inventory: &CreativeInventory,
) {
    let (carried_state, carried_count) = inventory
        .carried_stack()
        .map(|stack| (stack.item_kind().legacy_fields().0, stack.count()))
        .unwrap_or((0, 0));
    log.line(
        storage,
        format_args!(
            "inventory_action,action={action},changed={},selection={:?},carried_state={carried_state},carried_count={carried_count}",
            result == CreativeInventoryAction::Changed,
            inventory.selection()
        ),
    );
}

fn flush_inventory_trace(storage: &mut PspStorage, log: &mut SessionLog) {
    log.flush(storage);
}

fn make_hud(
    visible: bool,
    quick_actions_open: bool,
    pause_open: bool,
    inventory_open: bool,
    creative_inventory: &CreativeInventory,
    hotbar: &CreativeHotbar,
    stats: &RuntimeStats,
    player: &PlayerController,
    world: &InteractiveWorld,
    input: &InputState,
    tick: u64,
    edram_used: u32,
    edram_free: u32,
    tracked_peak: u64,
    cpu_mhz: i32,
) -> PlatformResult<HudText> {
    let mut text = HudText::new();
    if pause_open {
        text.push(format_args!("RUSTCRAFT PSP 152"))?;
        text.push(format_args!("PAUSED"))?;
        text.push(format_args!("START OR CIRCLE RESUME"))?;
        text.push(format_args!("HOLD START TO EXIT"))?;
        text.push(format_args!("HOME SYSTEM EXIT"))?;
        return Ok(text);
    }
    if quick_actions_open {
        text.push(format_args!("RUSTCRAFT PSP 152"))?;
        text.push(format_args!("QUICK ACTIONS"))?;
        text.push(format_args!(
            "DEBUG INFO {}",
            if visible { "ON" } else { "OFF" }
        ))?;
        text.push(format_args!("CROSS TOGGLE DEBUG INFO"))?;
        text.push(format_args!("CIRCLE OR SELECT BACK"))?;
        return Ok(text);
    }
    if inventory_open {
        text.push(format_args!(
            "CREATIVE INV TAB {:?} PAGE {}/{} CARRY {}",
            creative_inventory.tab(),
            creative_inventory.scroll_row() + 1,
            creative_inventory
                .catalog_item_count()
                .div_ceil(9)
                .saturating_sub(4)
                .max(1),
            creative_inventory.carried_stack().map_or_else(
                || String::from("EMPTY"),
                |carried| alloc::format!(
                    "{} X{}",
                    creative_item_name(carried.item_kind()),
                    carried.count()
                )
            )
        ))?;
        text.push(format_args!("NUB/DPAD MOVE UP:TABS DOWN:GRID/HOTBAR"))?;
        text.push(format_args!(
            "CROSS:PICK 1; MOVE DOWN TO BAR; CROSS:STORE 1"
        ))?;
        text.push(format_args!(
            "L:STACK R:HALF SQUARE+CROSS:QUICK CIRCLE:CLOSE"
        ))?;
        return Ok(text);
    }
    if !visible {
        return Ok(text);
    }
    text.push(format_args!("RUSTCRAFT PSP 152"))?;
    text.push(format_args!(
        "FPS {} FT {}MS TPS {}",
        stats.fps,
        stats.frame_micros / 1000,
        stats.tps
    ))?;
    text.push(format_args!(
        "FREE {}M MAX {}M",
        stats.last_memory.free_user_ram / (1024 * 1024),
        stats.last_memory.largest_contiguous_user_ram / (1024 * 1024)
    ))?;
    text.push(format_args!(
        "POOL {}K PEAK {}K",
        stats.tracked_bytes / 1024,
        tracked_peak / 1024
    ))?;
    text.push(format_args!(
        "EDRAM {}K FREE {}K",
        edram_used / 1024,
        edram_free / 1024
    ))?;
    text.push(format_args!(
        "CHUNK {} SEC {} TICK {}",
        world.chunks.resident_chunk_count(),
        world.chunks.section_count(),
        tick
    ))?;
    text.push(format_args!(
        "VERT {} TRI {} CPU {}M",
        world.vertex_count(),
        world.vertex_count() / 3,
        cpu_mhz
    ))?;
    let position = player.position();
    text.push(format_args!(
        "XYZ {} {} {}",
        fixed_tenths(position.x),
        fixed_tenths(position.y),
        fixed_tenths(position.z)
    ))?;
    text.push(format_args!(
        "YAW {} PITCH {}",
        fixed_tenths(f64::from(player.yaw_units()) / 256.0),
        fixed_tenths(f64::from(player.pitch_units()) / 256.0)
    ))?;
    let (selected_state, selected_count) = hotbar
        .selected_stack()
        .map(|stack| (stack.item_kind().legacy_fields().0, stack.count()))
        .unwrap_or((0, 0));
    text.push(format_args!(
        "SLOT {}/9 ID {} X{} INPUT {}",
        hotbar.selected_slot() + 1,
        selected_state,
        selected_count,
        input_label(input.held)
    ))?;
    text.push(format_args!("BUILD {}", BUILD_ID))?;
    Ok(text)
}

fn creative_block_name(legacy_id: u16) -> &'static str {
    match legacy_id {
        1 => "STONE",
        2 => "GRASS",
        3 => "DIRT",
        4 => "COBBLESTONE",
        5 => "OAK PLANKS",
        7 => "BEDROCK",
        12 => "SAND",
        13 => "GRAVEL",
        14 => "GOLD ORE",
        15 => "IRON ORE",
        16 => "COAL ORE",
        _ => "UNKNOWN",
    }
}

fn creative_item_name(item: ItemKind) -> &'static str {
    match item {
        ItemKind::Block(state) => creative_block_name(state.legacy_id().raw()),
        ItemKind::Bucket(BucketKind::Empty) => "EMPTY BUCKET",
        ItemKind::Bucket(BucketKind::Water) => "WATER BUCKET",
        ItemKind::Bucket(BucketKind::Lava) => "LAVA BUCKET",
    }
}

fn default_hud() -> PlatformResult<HudText> {
    let mut text = HudText::new();
    text.push(format_args!("RUSTCRAFT PSP 152"))?;
    text.push(format_args!(
        "SELECT {} START PAUSE",
        if cfg!(feature = "framebuffer-snapshot") {
            "CAPTURE"
        } else {
            "QUICK"
        }
    ))?;
    Ok(text)
}

fn input_label(buttons: Buttons) -> &'static str {
    if buttons.contains(Buttons::CROSS) {
        "ATTACK"
    } else if buttons.contains(Buttons::CIRCLE) {
        "USE"
    } else if buttons.contains(Buttons::TRIANGLE) {
        "JUMP"
    } else if buttons.contains(Buttons::SQUARE) {
        "SNEAK"
    } else if buttons.contains(Buttons::L_TRIGGER | Buttons::R_TRIGGER) {
        "TRIGGER CHORD"
    } else if buttons.contains(Buttons::L_TRIGGER) {
        "LOOK LEFT"
    } else if buttons.contains(Buttons::R_TRIGGER) {
        "LOOK RIGHT"
    } else if buttons.contains(Buttons::UP) {
        "LOOK UP"
    } else if buttons.contains(Buttons::DOWN) {
        "LOOK DOWN"
    } else if buttons.contains(Buttons::LEFT) {
        "HOTBAR PREV"
    } else if buttons.contains(Buttons::RIGHT) {
        "HOTBAR NEXT"
    } else if buttons.contains(Buttons::START) {
        "PAUSE"
    } else if buttons.contains(Buttons::SELECT) {
        if cfg!(feature = "framebuffer-snapshot") {
            "FRAME CAPTURE"
        } else {
            "QUICK ACTIONS"
        }
    } else {
        "NUB/NONE"
    }
}

fn fixed_tenths(value: f64) -> FixedTenths {
    FixedTenths((value * 10.0) as i32)
}

struct FixedTenths(i32);

impl fmt::Display for FixedTenths {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.0;
        let sign = if value < 0 { "-" } else { "" };
        let magnitude = value.unsigned_abs();
        write!(formatter, "{sign}{}.{:01}", magnitude / 10, magnitude % 10)
    }
}

struct HudText {
    lines: [[u8; 48]; 11],
    lengths: [u8; 11],
    count: usize,
}

impl HudText {
    fn new() -> Self {
        Self {
            lines: [[b' '; 48]; 11],
            lengths: [0; 11],
            count: 0,
        }
    }

    fn push(&mut self, arguments: fmt::Arguments<'_>) -> PlatformResult<()> {
        let line = self
            .lines
            .get_mut(self.count)
            .ok_or_else(|| invalid_error(Operation::Render))?;
        let mut writer = FixedWriter {
            bytes: line,
            len: 0,
        };
        writer
            .write_fmt(arguments)
            .map_err(|_| invalid_error(Operation::Render))?;
        self.lengths[self.count] = writer.len as u8;
        self.count += 1;
        Ok(())
    }
}

struct FixedWriter<'a> {
    bytes: &'a mut [u8],
    len: usize,
}

impl fmt::Write for FixedWriter<'_> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len.checked_add(value.len()).ok_or(fmt::Error)?;
        if end > self.bytes.len() || !value.is_ascii() {
            return Err(fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn build_hud_vertices(text: &HudText) -> PlatformResult<Vec<RenderVertex>> {
    build_hud_vertices_with_crosshair(text, true)
}

fn build_hud_vertices_without_crosshair(text: &HudText) -> PlatformResult<Vec<RenderVertex>> {
    build_hud_vertices_with_crosshair(text, false)
}

fn build_inventory_hud_vertices(text: &HudText) -> PlatformResult<Vec<RenderVertex>> {
    // Keep the short control legend below the inventory panel at 480×272.
    build_hud_vertices_at(text, false, 204.0)
}

fn build_hotbar_bar_vertices(
    selected_slot: u8,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    if usize::from(selected_slot) >= HOTBAR_SLOT_COUNT {
        return Err(invalid_error(Operation::Render));
    }
    vertices.clear();
    append_gui_sprite_quad(
        vertices,
        HOTBAR_BAR_LEFT,
        HOTBAR_BAR_TOP,
        0.0,
        HOTBAR_BACKGROUND_RECT,
    );
    append_gui_sprite_quad(
        vertices,
        HOTBAR_BAR_LEFT - 1.0 + f32::from(selected_slot) * f32::from(HOTBAR_SLOT_SPACING),
        HOTBAR_BAR_TOP - 1.0,
        -0.002,
        HOTBAR_SELECTED_RECT,
    );
    Ok(())
}

fn append_gui_sprite_quad(
    vertices: &mut Vec<RenderVertex>,
    x: f32,
    top: f32,
    depth: f32,
    source: [u16; 4],
) {
    let [source_x, source_y, width, height] = source;
    let width_f = f32::from(width);
    let height_f = f32::from(height);
    let corners = [
        [x, top, depth],
        [x + width_f, top, depth],
        [x + width_f, top - height_f, depth],
        [x, top - height_f, depth],
    ];
    let u0 = (f32::from(source_x) + 0.5) / f32::from(HOTBAR_TEXTURE_WIDTH);
    let v0 = (f32::from(source_y) + 0.5) / f32::from(HOTBAR_TEXTURE_HEIGHT);
    let u1 = (f32::from(source_x + width - 1) + 0.5) / f32::from(HOTBAR_TEXTURE_WIDTH);
    let v1 = (f32::from(source_y + height - 1) + 0.5) / f32::from(HOTBAR_TEXTURE_HEIGHT);
    let uvs = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
    append_textured_quad(vertices, corners, uvs, rgba(255, 255, 255, 255));
}

fn build_hotbar_icon_vertices(
    hotbar: &CreativeHotbar,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    vertices.clear();
    for (index, stack) in hotbar.slots().iter().enumerate() {
        let Some(stack) = stack else {
            continue;
        };
        let x = HOTBAR_BAR_LEFT + 3.0 + index as f32 * f32::from(HOTBAR_SLOT_SPACING);
        let y = -HOTBAR_BAR_TOP + 3.0;
        append_creative_item_icon(vertices, stack.item_kind(), x, y, -0.008)?;
    }
    if vertices.len() > RENDERER_VERTICES {
        return Err(PlatformError::new(
            Operation::Render,
            rustcraft_platform_api::ErrorKind::BudgetExceeded,
            0,
        ));
    }
    Ok(())
}

fn build_creative_inventory_panel_vertices(pixels: &[u8]) -> PlatformResult<Vec<RenderVertex>> {
    if pixels.len() != CREATIVE_INVENTORY_PANEL_BYTES {
        return Err(invalid_error(Operation::Read));
    }
    let rectangles = merge_rgba8888_runs(
        CREATIVE_INVENTORY_PANEL_WIDTH,
        CREATIVE_INVENTORY_PANEL_HEIGHT,
        pixels,
    )
    .map_err(|_| allocation_error())?;
    let vertex_count = rectangles
        .len()
        .checked_mul(6)
        .ok_or_else(|| invalid_error(Operation::Render))?;
    if vertex_count > RENDERER_VERTICES {
        return Err(PlatformError::new(
            Operation::Render,
            rustcraft_platform_api::ErrorKind::BudgetExceeded,
            0,
        ));
    }
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(vertex_count)
        .map_err(|_| allocation_error())?;
    for RgbaRect {
        x,
        y,
        width,
        height,
        rgba: [red, green, blue, alpha],
    } in rectangles
    {
        append_rect(
            &mut vertices,
            CREATIVE_INVENTORY_PANEL_LEFT + f32::from(x),
            -(CREATIVE_INVENTORY_PANEL_TOP + f32::from(y)),
            f32::from(width),
            f32::from(height),
            0.0,
            rgba(red, green, blue, alpha),
        );
    }
    Ok(vertices)
}

fn build_inventory_dim_vertices() -> PlatformResult<Vec<RenderVertex>> {
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(6)
        .map_err(|_| allocation_error())?;
    append_rect(
        &mut vertices,
        0.012,
        0.0,
        480.0,
        272.0,
        0.0,
        rgba(0, 0, 0, 128),
    );
    Ok(vertices)
}

fn build_creative_inventory_icon_vertices(
    inventory: &CreativeInventory,
    hotbar: &CreativeHotbar,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    vertices.clear();
    for cell in 0..45 {
        let Some(item_kind) = inventory.visible_catalog_entry(cell) else {
            continue;
        };
        let column = cell % 9;
        let row = cell / 9;
        let x = CREATIVE_INVENTORY_PANEL_LEFT
            + CREATIVE_INVENTORY_GRID_LEFT
            + column as f32 * CREATIVE_INVENTORY_SLOT_SPACING;
        let y = CREATIVE_INVENTORY_PANEL_TOP
            + CREATIVE_INVENTORY_GRID_TOP
            + row as f32 * CREATIVE_INVENTORY_SLOT_SPACING;
        append_creative_item_icon(vertices, item_kind, x, y, -0.008)?;
    }
    for (index, stack) in hotbar.slots().iter().enumerate() {
        let Some(stack) = stack else {
            continue;
        };
        let x = CREATIVE_INVENTORY_PANEL_LEFT
            + CREATIVE_INVENTORY_GRID_LEFT
            + index as f32 * CREATIVE_INVENTORY_SLOT_SPACING;
        let y = CREATIVE_INVENTORY_PANEL_TOP + CREATIVE_INVENTORY_HOTBAR_TOP;
        append_creative_item_icon(vertices, stack.item_kind(), x, y, -0.008)?;
    }
    for (index, tab) in CreativeInventoryTab::ALL.into_iter().enumerate() {
        let Some(block_state) = inventory.tab_icon_state(tab) else {
            continue;
        };
        let x = CREATIVE_INVENTORY_TABS_LEFT
            + index as f32 * f32::from(CREATIVE_INVENTORY_TAB_WIDTH)
            + 7.0;
        let y = CREATIVE_INVENTORY_TABS_TOP + 8.0;
        append_creative_block_icon(vertices, block_state, x, y, -0.014)?;
    }
    if vertices.len() > RENDERER_VERTICES {
        return Err(PlatformError::new(
            Operation::Render,
            rustcraft_platform_api::ErrorKind::BudgetExceeded,
            0,
        ));
    }
    Ok(())
}

fn build_creative_inventory_cursor_vertices(
    selection: CreativeInventorySelection,
    inventory: &CreativeInventory,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    let (slot_x, slot_y) = match selection {
        CreativeInventorySelection::Catalog(index)
            if usize::from(index) < inventory.catalog_item_count() =>
        {
            let visible_index =
                usize::from(index).saturating_sub(usize::from(inventory.scroll_row()) * 9);
            (
                CREATIVE_INVENTORY_GRID_LEFT
                    + (visible_index % 9) as f32 * CREATIVE_INVENTORY_SLOT_SPACING,
                CREATIVE_INVENTORY_GRID_TOP
                    + (visible_index / 9) as f32 * CREATIVE_INVENTORY_SLOT_SPACING,
            )
        }
        CreativeInventorySelection::Hotbar(index) if usize::from(index) < HOTBAR_SLOT_COUNT => (
            CREATIVE_INVENTORY_GRID_LEFT + f32::from(index) * CREATIVE_INVENTORY_SLOT_SPACING,
            CREATIVE_INVENTORY_HOTBAR_TOP,
        ),
        CreativeInventorySelection::Tab(_) => {
            vertices.clear();
            return Ok(());
        }
        _ => return Err(invalid_error(Operation::Render)),
    };
    vertices.clear();
    append_gui_sprite_quad(
        vertices,
        CREATIVE_INVENTORY_PANEL_LEFT + slot_x - 3.0,
        -(CREATIVE_INVENTORY_PANEL_TOP + slot_y - 2.0),
        -0.012,
        HOTBAR_SELECTED_RECT,
    );
    Ok(())
}

fn build_creative_inventory_tab_vertices(
    rectangles: &[RgbaRect],
    inventory: &CreativeInventory,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    vertices.clear();
    for (index, tab) in CreativeInventoryTab::ALL.into_iter().enumerate() {
        let selected = inventory.selection() == CreativeInventorySelection::Tab(tab);
        let source_y = if selected { 32 } else { 0 };
        append_inventory_raster_crop(
            vertices,
            rectangles,
            [
                index as u16 * CREATIVE_INVENTORY_TAB_WIDTH,
                source_y,
                28,
                32,
            ],
            CREATIVE_INVENTORY_TABS_LEFT + index as f32 * f32::from(CREATIVE_INVENTORY_TAB_WIDTH),
            CREATIVE_INVENTORY_TABS_TOP,
            -0.010,
        );
    }
    append_inventory_raster_crop(
        vertices,
        rectangles,
        [112, 0, 12, 15],
        CREATIVE_INVENTORY_SCROLLBAR_LEFT,
        CREATIVE_INVENTORY_SCROLLBAR_TOP + f32::from(inventory.scrollbar_thumb_offset()),
        -0.010,
    );
    if vertices.len() > RENDERER_VERTICES {
        return Err(PlatformError::new(
            Operation::Render,
            rustcraft_platform_api::ErrorKind::BudgetExceeded,
            0,
        ));
    }
    Ok(())
}

fn append_inventory_raster_crop(
    vertices: &mut Vec<RenderVertex>,
    rectangles: &[RgbaRect],
    source: [u16; 4],
    destination_x: f32,
    destination_top: f32,
    depth: f32,
) {
    let [source_x, source_y, source_width, source_height] = source;
    let source_right = source_x + source_width;
    let source_bottom = source_y + source_height;
    for rectangle in rectangles {
        let left = rectangle.x.max(source_x);
        let top = rectangle.y.max(source_y);
        let right = (rectangle.x + rectangle.width).min(source_right);
        let bottom = (rectangle.y + rectangle.height).min(source_bottom);
        if left >= right || top >= bottom {
            continue;
        }
        append_rect(
            vertices,
            destination_x + f32::from(left - source_x),
            -(destination_top + f32::from(top - source_y)),
            f32::from(right - left),
            f32::from(bottom - top),
            depth,
            rgba(
                rectangle.rgba[0],
                rectangle.rgba[1],
                rectangle.rgba[2],
                rectangle.rgba[3],
            ),
        );
    }
}

fn append_creative_block_icon(
    vertices: &mut Vec<RenderVertex>,
    block_state: BlockState,
    x: f32,
    y: f32,
    depth: f32,
) -> PlatformResult<()> {
    let top_tile = TextureTile::for_hotbar_block_state_face(block_state, HotbarBlockFace::Top)
        .ok_or_else(|| invalid_error(Operation::Render))?;
    let left_tile = TextureTile::for_hotbar_block_state_face(block_state, HotbarBlockFace::Left)
        .ok_or_else(|| invalid_error(Operation::Render))?;
    let right_tile = TextureTile::for_hotbar_block_state_face(block_state, HotbarBlockFace::Right)
        .ok_or_else(|| invalid_error(Operation::Render))?;
    append_hotbar_icon_face(
        vertices,
        [
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0],
        ],
        top_tile,
        hotbar_face_color(HotbarBlockFace::Top),
        x,
        y,
        depth,
    );
    append_hotbar_icon_face(
        vertices,
        [
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [0.0, 1.0, 0.0],
        ],
        left_tile,
        hotbar_face_color(HotbarBlockFace::Left),
        x,
        y,
        depth,
    );
    append_hotbar_icon_face(
        vertices,
        [
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ],
        right_tile,
        hotbar_face_color(HotbarBlockFace::Right),
        x,
        y,
        depth,
    );
    Ok(())
}

fn append_creative_item_icon(
    vertices: &mut Vec<RenderVertex>,
    item: ItemKind,
    x: f32,
    y: f32,
    depth: f32,
) -> PlatformResult<()> {
    if let Some(block_state) = item.block_state() {
        return append_creative_block_icon(vertices, block_state, x, y, depth);
    }
    let tile = TextureTile::for_inventory_item(item).ok_or_else(|| invalid_error(Operation::Render))?;
    let corners = [[x, y, depth], [x + 16.0, y, depth], [x + 16.0, y - 16.0, depth], [x, y - 16.0, depth]];
    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|uv| tile.atlas_uv(uv));
    append_textured_quad(vertices, corners, uvs, rgba(255, 255, 255, 255));
    Ok(())
}

fn hotbar_face_color(face: HotbarBlockFace) -> u32 {
    let shade = face.legacy_152_shade();
    rgba(shade, shade, shade, 255)
}

fn append_hotbar_icon_face(
    vertices: &mut Vec<RenderVertex>,
    block_corners: [[f32; 3]; 4],
    tile: TextureTile,
    color: u32,
    origin_x: f32,
    origin_y: f32,
    depth: f32,
) {
    const UV_CORNERS: [[f32; 2]; 4] = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    let mut corners = [[0.0; 3]; 4];
    for (output, block_vertex) in corners.iter_mut().zip(block_corners) {
        let projected = project_legacy_152_item_block_vertex(block_vertex);
        *output = [
            origin_x + 8.0 + projected[0],
            -(origin_y + 8.0 + projected[1]),
            depth,
        ];
    }
    let uvs = UV_CORNERS.map(|uv| tile.atlas_uv(uv));
    append_textured_quad(vertices, corners, uvs, color);
}

fn append_textured_quad(
    vertices: &mut Vec<RenderVertex>,
    corners: [[f32; 3]; 4],
    uvs: [[f32; 2]; 4],
    color: u32,
) {
    for index in [0, 3, 2, 0, 2, 1] {
        vertices.push(RenderVertex::new(uvs[index], color, corners[index]));
    }
}

fn build_hud_vertices_with_crosshair(
    text: &HudText,
    show_crosshair: bool,
) -> PlatformResult<Vec<RenderVertex>> {
    build_hud_vertices_at(text, show_crosshair, 4.0)
}

fn build_hud_vertices_at(
    text: &HudText,
    show_crosshair: bool,
    top: f32,
) -> PlatformResult<Vec<RenderVertex>> {
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(8192)
        .map_err(|_| allocation_error())?;
    let max_chars = text.lengths[..text.count]
        .iter()
        .copied()
        .max()
        .unwrap_or(0) as usize;
    if text.count != 0 {
        let width = (max_chars * 8 + 16).min(460) as f32;
        let height = (text.count * 12 + 16) as f32;
        append_rect(
            &mut vertices,
            4.0,
            -top,
            width,
            height,
            0.012,
            rgba(24, 31, 42, 236),
        );
    }
    for line_index in 0..text.count {
        let bytes = &text.lines[line_index][..usize::from(text.lengths[line_index])];
        for (char_index, character) in bytes.iter().copied().enumerate() {
            let rows = glyph_rows(character.to_ascii_uppercase());
            for (row, bits) in rows.into_iter().enumerate() {
                let mut column = 0;
                while column < 3 {
                    if bits & (1 << (2 - column)) == 0 {
                        column += 1;
                        continue;
                    }
                    let start = column;
                    while column < 3 && bits & (1 << (2 - column)) != 0 {
                        column += 1;
                    }
                    let x = 10.0 + char_index as f32 * 8.0 + start as f32 * 2.0;
                    let y = top + 4.0 + line_index as f32 * 12.0 + row as f32 * 2.0;
                    append_rect(
                        &mut vertices,
                        x,
                        -y,
                        (column - start) as f32 * 2.0,
                        2.0,
                        0.0,
                        rgba(250, 250, 250, 255),
                    );
                }
            }
        }
    }
    if show_crosshair {
        // Center crosshair remains visible when no block is targeted.
        append_rect(
            &mut vertices,
            238.0,
            -137.0,
            4.0,
            2.0,
            0.0,
            rgba(255, 255, 255, 255),
        );
        append_rect(
            &mut vertices,
            239.0,
            -136.0,
            2.0,
            4.0,
            0.0,
            rgba(255, 255, 255, 255),
        );
    }
    if vertices.len() > RENDERER_VERTICES {
        return Err(PlatformError::new(
            Operation::Render,
            rustcraft_platform_api::ErrorKind::BudgetExceeded,
            0,
        ));
    }
    Ok(vertices)
}

fn glyph_rows(character: u8) -> [u8; 5] {
    match character {
        b'A' => [2, 5, 7, 5, 5],
        b'B' => [6, 5, 6, 5, 6],
        b'C' => [3, 4, 4, 4, 3],
        b'D' => [6, 5, 5, 5, 6],
        b'E' => [7, 4, 6, 4, 7],
        b'F' => [7, 4, 6, 4, 4],
        b'G' => [3, 4, 5, 5, 3],
        b'H' => [5, 5, 7, 5, 5],
        b'I' => [7, 2, 2, 2, 7],
        b'J' => [1, 1, 1, 5, 2],
        b'K' => [5, 5, 6, 5, 5],
        b'L' => [4, 4, 4, 4, 7],
        b'M' => [5, 7, 7, 5, 5],
        b'N' => [5, 7, 7, 7, 5],
        b'O' => [2, 5, 5, 5, 2],
        b'P' => [6, 5, 6, 4, 4],
        b'Q' => [2, 5, 5, 7, 3],
        b'R' => [6, 5, 6, 5, 5],
        b'S' => [3, 4, 2, 1, 6],
        b'T' => [7, 2, 2, 2, 2],
        b'U' => [5, 5, 5, 5, 7],
        b'V' => [5, 5, 5, 5, 2],
        b'W' => [5, 5, 7, 7, 5],
        b'X' => [5, 5, 2, 5, 5],
        b'Y' => [5, 5, 2, 2, 2],
        b'Z' => [7, 1, 2, 4, 7],
        b'0' => [7, 5, 5, 5, 7],
        b'1' => [2, 6, 2, 2, 7],
        b'2' => [6, 1, 2, 4, 7],
        b'3' => [6, 1, 2, 1, 6],
        b'4' => [5, 5, 7, 1, 1],
        b'5' => [7, 4, 6, 1, 6],
        b'6' => [3, 4, 6, 5, 2],
        b'7' => [7, 1, 2, 2, 2],
        b'8' => [2, 5, 2, 5, 2],
        b'9' => [2, 5, 3, 1, 6],
        b'-' => [0, 0, 7, 0, 0],
        b'.' => [0, 0, 0, 0, 2],
        b':' => [0, 2, 0, 2, 0],
        b'/' => [1, 1, 2, 4, 4],
        b'+' => [0, 2, 7, 2, 0],
        b'<' => [1, 2, 4, 2, 1],
        b'>' => [4, 2, 1, 2, 4],
        _ => [0; 5],
    }
}

fn hud_model(view: &rustcraft_core::player::PlayerView) -> PlatformResult<Matrix4> {
    let forward = normalize(subtract(view.target, view.eye))?;
    let right = normalize(cross(forward, view.up))?;
    let up = normalize(cross(right, forward))?;
    let distance = 0.45_f32;
    let world_per_pixel = 2.0 * distance * libm::tanf(31.0_f32.to_radians()) / 272.0;
    let center_x = 240.0 * world_per_pixel;
    let center_y = 136.0 * world_per_pixel;
    let position = [
        view.eye[0] + forward[0] * distance - right[0] * center_x + up[0] * center_y,
        view.eye[1] + forward[1] * distance - right[1] * center_x + up[1] * center_y,
        view.eye[2] + forward[2] * distance - right[2] * center_x + up[2] * center_y,
    ];
    Ok(Matrix4([
        right[0] * world_per_pixel,
        right[1] * world_per_pixel,
        right[2] * world_per_pixel,
        0.0,
        up[0] * world_per_pixel,
        up[1] * world_per_pixel,
        up[2] * world_per_pixel,
        0.0,
        forward[0],
        forward[1],
        forward[2],
        0.0,
        position[0],
        position[1],
        position[2],
        1.0,
    ]))
}

fn build_dropped_item_vertices<const CAPACITY: usize>(
    dropped_items: &DroppedItemPool<CAPACITY>,
    yaw_units: i32,
    render_origin: BlockPos,
    vertices: &mut Vec<RenderVertex>,
) -> PlatformResult<()> {
    vertices.clear();
    let yaw = f64::from(yaw_units) * (core::f64::consts::PI / (180.0 * 256.0));
    let sin_yaw = libm::sin(yaw);
    let cos_yaw = libm::cos(yaw);
    let right = [cos_yaw, 0.0, -sin_yaw];
    let forward = [sin_yaw, 0.0, cos_yaw];
    let half_width = 0.125;
    let half_height = 0.125;
    for item in dropped_items.items().iter().flatten() {
        let tile = TextureTile::for_inventory_item(item.stack().item_kind())
            .ok_or_else(|| invalid_error(Operation::Render))?;
        let position = item.position();
        let center = [
            position.x - f64::from(render_origin.x),
            position.y - f64::from(render_origin.y),
            position.z - f64::from(render_origin.z),
        ];
        if center.iter().any(|component| component.abs() > 64.0) {
            continue;
        }
        for horizontal in [right, forward] {
            let corners = [
                [
                    center[0] - horizontal[0] * half_width,
                    center[1] - half_height,
                    center[2] - horizontal[2] * half_width,
                ],
                [
                    center[0] + horizontal[0] * half_width,
                    center[1] - half_height,
                    center[2] + horizontal[2] * half_width,
                ],
                [
                    center[0] + horizontal[0] * half_width,
                    center[1] + half_height,
                    center[2] + horizontal[2] * half_width,
                ],
                [
                    center[0] - horizontal[0] * half_width,
                    center[1] + half_height,
                    center[2] - horizontal[2] * half_width,
                ],
            ];
            let uvs = [
                tile.atlas_uv([0.0, 1.0]),
                tile.atlas_uv([1.0, 1.0]),
                tile.atlas_uv([1.0, 0.0]),
                tile.atlas_uv([0.0, 0.0]),
            ];
            append_double_sided_item_quad(vertices, corners, uvs);
        }
    }
    Ok(())
}

fn append_double_sided_item_quad(
    vertices: &mut Vec<RenderVertex>,
    corners: [[f64; 3]; 4],
    uvs: [[f32; 2]; 4],
) {
    for indices in [[0, 1, 2, 0, 2, 3], [0, 2, 1, 0, 3, 2]] {
        for index in indices {
            let point = corners[index];
            vertices.push(RenderVertex::new(
                uvs[index],
                0xffff_ffff,
                [point[0] as f32, point[1] as f32, point[2] as f32],
            ));
        }
    }
}

fn selection_mesh_vertices() -> PlatformResult<Vec<RenderVertex>> {
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(12 * 36)
        .map_err(|_| allocation_error())?;
    let thickness = 0.035;
    let low = 0.0;
    let high = 1.0;
    for (x0, x1) in [(low, thickness), (high - thickness, high)] {
        for (y0, y1) in [(low, thickness), (high - thickness, high)] {
            append_box(
                &mut vertices,
                [x0, y0, low],
                [x1, y1, high],
                rgba(255, 224, 64, 255),
            );
        }
    }
    for (y0, y1) in [(low, thickness), (high - thickness, high)] {
        for (z0, z1) in [(low, thickness), (high - thickness, high)] {
            append_box(
                &mut vertices,
                [low, y0, z0],
                [high, y1, z1],
                rgba(255, 224, 64, 255),
            );
        }
    }
    for (x0, x1) in [(low, thickness), (high - thickness, high)] {
        for (z0, z1) in [(low, thickness), (high - thickness, high)] {
            append_box(
                &mut vertices,
                [x0, low, z0],
                [x1, high, z1],
                rgba(255, 224, 64, 255),
            );
        }
    }
    Ok(vertices)
}

fn append_box(vertices: &mut Vec<RenderVertex>, min: [f32; 3], max: [f32; 3], color: u32) {
    let corners = [
        [min[0], min[1], max[2]],
        [min[0], max[1], max[2]],
        [max[0], max[1], max[2]],
        [max[0], min[1], max[2]],
        [min[0], min[1], min[2]],
        [min[0], max[1], min[2]],
        [max[0], max[1], min[2]],
        [max[0], min[1], min[2]],
    ];
    let faces = [
        [0, 3, 2, 1],
        [4, 5, 6, 7],
        [4, 0, 1, 5],
        [3, 7, 6, 2],
        [1, 2, 6, 5],
        [0, 4, 7, 3],
    ];
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    for face in faces {
        for index in [0, 1, 2, 0, 2, 3] {
            vertices.push(RenderVertex::new(uvs[index], color, corners[face[index]]));
        }
    }
}

fn append_rect(
    vertices: &mut Vec<RenderVertex>,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    depth: f32,
    color: u32,
) {
    let corners = [
        [x, y, depth],
        [x + width, y, depth],
        [x + width, y - height, depth],
        [x, y - height, depth],
    ];
    // Keep screen-space panels counter-clockwise for the GU's visible face.
    for index in [0, 3, 2, 0, 2, 1] {
        vertices.push(RenderVertex::new([0.0, 0.0], color, corners[index]));
    }
}

fn read_original_atlas(
    storage: &mut PspStorage,
    output: &mut [u8; TEXTURE_ATLAS_BYTES],
) -> PlatformResult<()> {
    let file = storage.open(TEXTURE_ATLAS_PATH, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != TEXTURE_ATLAS_BYTES as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, output)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
    }
}

fn read_original_hotbar_texture(storage: &mut PspStorage, output: &mut [u8]) -> PlatformResult<()> {
    if output.len() < HOTBAR_TEXTURE_BYTES {
        return Err(invalid_error(Operation::Read));
    }
    let file = storage.open(HOTBAR_TEXTURE_PATH, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != HOTBAR_TEXTURE_BYTES as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, &mut output[..HOTBAR_TEXTURE_BYTES])
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
    }
}

fn read_original_creative_inventory_panel(
    storage: &mut PspStorage,
    output: &mut [u8],
) -> PlatformResult<()> {
    if output.len() != CREATIVE_INVENTORY_PANEL_BYTES {
        return Err(invalid_error(Operation::Read));
    }
    let file = storage.open(CREATIVE_INVENTORY_PANEL_PATH, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != CREATIVE_INVENTORY_PANEL_BYTES as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, output)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
    }
}

fn read_original_creative_inventory_tabs(
    storage: &mut PspStorage,
    output: &mut [u8],
) -> PlatformResult<()> {
    if output.len() != CREATIVE_INVENTORY_TAB_TEXTURE_BYTES {
        return Err(invalid_error(Operation::Read));
    }
    let file = storage.open(CREATIVE_INVENTORY_TABS_PATH, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != CREATIVE_INVENTORY_TAB_TEXTURE_BYTES as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, output)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
    }
}

fn read_optional_liquid_animation_bundle(
    storage: &mut PspStorage,
    log: &mut SessionLog,
) -> Option<Box<AlignedLiquidAnimationBundle>> {
    let file = match storage.open(LIQUID_ANIMATION_PATH, OpenOptions::READ) {
        Ok(file) => file,
        Err(error) => {
            log.line(
                storage,
                format_args!(
                    "liquid_animation,available=false,stage=open,kind={:?},code={}",
                    error.kind, error.code
                ),
            );
            return None;
        }
    };
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != LiquidTextureAnimation::BUNDLE_BYTES as u64 {
            return Err(invalid_error(Operation::Read));
        }
        let mut allocation = Box::<AlignedLiquidAnimationBundle>::try_new_uninit()
            .map_err(|_| allocation_error())?;
        // Initialize directly in the aligned heap allocation; keep the 100 KiB
        // frame bundle off the PSP stack while satisfying read_exact's slice.
        unsafe {
            core::ptr::write_bytes(
                allocation.as_mut_ptr().cast::<u8>(),
                0,
                LiquidTextureAnimation::BUNDLE_BYTES,
            );
        }
        let mut bundle = unsafe { allocation.assume_init() };
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, &mut bundle.0)?;
        if !valid_liquid_animation_header(&bundle.0) {
            return Err(invalid_error(Operation::Read));
        }
        Ok(bundle)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(bundle), Ok(())) => {
            log.line(storage, "liquid_animation,available=true,frame_bytes=1024");
            Some(bundle)
        }
        (Ok(_), Err(error)) => {
            log.line(
                storage,
                format_args!(
                    "liquid_animation,available=false,stage=close,kind={:?},code={}",
                    error.kind, error.code
                ),
            );
            None
        }
        (Err(error), _) => {
            log.line(
                storage,
                format_args!(
                    "liquid_animation,available=false,stage=read,kind={:?},code={}",
                    error.kind, error.code
                ),
            );
            None
        }
    }
}

fn valid_liquid_animation_header(bytes: &[u8]) -> bool {
    bytes.get(0..4) == Some(b"RCFL")
        && bytes.get(4..6) == Some(&1_u16.to_le_bytes())
        && bytes.get(6..8) == Some(&LiquidTextureAnimation::FRAME_WIDTH.to_le_bytes())
        && bytes.get(8..10) == Some(&LiquidTextureAnimation::FRAME_HEIGHT.to_le_bytes())
        && bytes.get(10..12) == Some(&32_u16.to_le_bytes())
        && bytes.get(12..14) == Some(&32_u16.to_le_bytes())
        && bytes.get(14..16) == Some(&20_u16.to_le_bytes())
        && bytes.get(16..18) == Some(&16_u16.to_le_bytes())
        && bytes.get(18..20) == Some(&0_u16.to_le_bytes())
}

#[repr(align(16))]
struct AlignedTexture([u8; RENDERER_TEXTURE_BYTES]);

#[repr(align(16))]
struct AlignedLiquidAnimationBundle([u8; LiquidTextureAnimation::BUNDLE_BYTES]);

fn memory_snapshot(
    heap: &HeapAccounting,
) -> PlatformResult<rustcraft_platform_api::MemorySnapshot> {
    PspDiagnostics::new(heap).memory_snapshot()
}

struct SessionLog {
    file: Option<i32>,
    buffer: [u8; 2048],
    length: usize,
    written: u64,
    enabled: bool,
    last_error: Option<PlatformError>,
}

impl SessionLog {
    fn open(storage: &mut PspStorage) -> Self {
        let mut log = Self {
            file: None,
            buffer: [0; 2048],
            length: 0,
            written: 0,
            enabled: false,
            last_error: None,
        };
        match storage.open_dir(DIAGNOSTIC_DIRECTORY) {
            Ok(directory) => {
                if let Err(error) = storage.close_dir(directory) {
                    psp::dprintln!(
                        "RUSTCRAFT_LOG_DIRECTORY_CLOSE_ERROR kind={:?} code={:#x}",
                        error.kind,
                        error.code as u32
                    );
                }
            }
            Err(_) if storage.create_dir(DIAGNOSTIC_DIRECTORY).is_ok() => {}
            Err(error) => {
                psp::dprintln!(
                    "RUSTCRAFT_LOG_UNAVAILABLE directory={} kind={:?} code={:#x}",
                    DIAGNOSTIC_DIRECTORY,
                    error.kind,
                    error.code as u32
                );
                return log;
            }
        }
        match storage.open(
            LOG_PATH,
            OpenOptions {
                write: true,
                create: true,
                append: true,
                ..OpenOptions::default()
            },
        ) {
            Ok(file) => match storage.seek(file, 0, SeekFrom::End) {
                Ok(length) if length < LOG_MAX_BYTES => {
                    log.file = Some(file);
                    log.written = length;
                    log.enabled = true;
                }
                Ok(_) => {
                    let _ = storage.close(file);
                    psp::dprintln!(
                        "RUSTCRAFT_LOG_FULL path={} remove_or_copy_before_next_run",
                        LOG_PATH
                    );
                }
                Err(error) => {
                    let _ = storage.close(file);
                    log.last_error = Some(error);
                }
            },
            Err(error) => log.last_error = Some(error),
        }
        log
    }

    fn startup_stage(&mut self, storage: &mut PspStorage, stage: &str) {
        self.line(storage, format_args!("startup,stage={stage}"));
        if !self.flush(storage) {
            psp::dprintln!("RUSTCRAFT_BOOT_LOG_FLUSH_FAILED stage={stage}");
        }
    }

    #[cfg(any(
        feature = "glass-preview",
        feature = "glass-preview-empty",
        feature = "glass-preview-opaque"
    ))]
    fn render_diagnostic(
        &mut self,
        storage: &mut PspStorage,
        renderer: &HardwareRenderer,
        stage: &str,
    ) {
        let (command_list_bytes, command_list_capacity, pass_draw_counts) =
            renderer.render_debug_stats();
        self.line(
            storage,
            format_args!(
                "render_diag,stage={stage},command_list_bytes={command_list_bytes},capacity_bytes={command_list_capacity},opaque_draws={},cutout_draws={},translucent_draws={}",
                pass_draw_counts[0],
                pass_draw_counts[1],
                pass_draw_counts[2]
            ),
        );
        self.flush(storage);
    }

    fn line(&mut self, storage: &mut PspStorage, arguments: impl IntoLogArguments) {
        if !self.enabled {
            return;
        }
        let mut line = LineBuffer {
            bytes: [0; 512],
            length: 0,
        };
        if arguments.write_to(&mut line).is_err() || line.length + 1 > line.bytes.len() {
            self.disable(Some(invalid_error(Operation::Write)));
            return;
        }
        line.bytes[line.length] = b'\n';
        line.length += 1;
        if self.length + line.length > self.buffer.len() && !self.flush(storage) {
            return;
        }
        if self.written + self.length as u64 + line.length as u64 > LOG_MAX_BYTES {
            self.disable(None);
            return;
        }
        self.buffer[self.length..self.length + line.length]
            .copy_from_slice(&line.bytes[..line.length]);
        self.length += line.length;
    }

    fn flush(&mut self, storage: &mut PspStorage) -> bool {
        if !self.enabled || self.length == 0 {
            return self.enabled;
        }
        let Some(file) = self.file else {
            self.disable(None);
            return false;
        };
        let current = match storage.seek(file, 0, SeekFrom::End) {
            Ok(value) => value,
            Err(error) => {
                self.disable(Some(error));
                return false;
            }
        };
        if current + self.length as u64 > LOG_MAX_BYTES {
            self.disable(None);
            return false;
        }
        if let Err(error) =
            write_all(storage, file, &self.buffer[..self.length]).and_then(|()| storage.flush(file))
        {
            self.disable(Some(error));
            return false;
        }
        self.written = current + self.length as u64;
        self.length = 0;
        true
    }

    fn close(&mut self, storage: &mut PspStorage) -> PlatformResult<()> {
        let Some(file) = self.file.take() else {
            return Ok(());
        };
        storage.close(file)
    }

    fn disable(&mut self, error: Option<PlatformError>) {
        self.enabled = false;
        self.length = 0;
        if error.is_some() {
            self.last_error = error;
        }
    }
}

trait IntoLogArguments {
    fn write_to(self, line: &mut LineBuffer) -> fmt::Result;
}

impl IntoLogArguments for &str {
    fn write_to(self, line: &mut LineBuffer) -> fmt::Result {
        line.write_str(self)
    }
}

impl IntoLogArguments for fmt::Arguments<'_> {
    fn write_to(self, line: &mut LineBuffer) -> fmt::Result {
        line.write_fmt(self)
    }
}

struct LineBuffer {
    bytes: [u8; 512],
    length: usize,
}

impl fmt::Write for LineBuffer {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.length.checked_add(value.len()).ok_or(fmt::Error)?;
        if end > self.bytes.len() || !value.is_ascii() {
            return Err(fmt::Error);
        }
        self.bytes[self.length..end].copy_from_slice(value.as_bytes());
        self.length = end;
        Ok(())
    }
}

fn normalize(value: [f32; 3]) -> PlatformResult<[f32; 3]> {
    let length_squared = value[0] * value[0] + value[1] * value[1] + value[2] * value[2];
    if !length_squared.is_finite() || length_squared <= f32::EPSILON {
        return Err(invalid_error(Operation::Render));
    }
    let inverse = 1.0 / libm::sqrtf(length_squared);
    Ok([value[0] * inverse, value[1] * inverse, value[2] * inverse])
}

fn subtract(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn cross(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> u32 {
    u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16) | (u32::from(alpha) << 24)
}

fn chunk_error(_error: ChunkError) -> PlatformError {
    invalid_error(Operation::Memory)
}
fn chunk_mesh_error_code(error: ChunkMeshError) -> i32 {
    match error {
        ChunkMeshError::ChunkNotReady => 1,
        ChunkMeshError::Chunk(_) => 2,
        ChunkMeshError::UnsupportedBlockState(_) => 3,
        ChunkMeshError::UnsupportedBlockTexture(_) => 4,
        ChunkMeshError::VertexBudgetTooLarge => 5,
        ChunkMeshError::VertexBudgetExceeded => 6,
        ChunkMeshError::AllocationFailed => 7,
        ChunkMeshError::ArithmeticOverflow => 8,
        ChunkMeshError::StorageError => 9,
        ChunkMeshError::InvalidLayerRange => 10,
        ChunkMeshError::SourceChanged => 11,
    }
}

fn mesh_error(_error: ChunkMeshError) -> PlatformError {
    invalid_error(Operation::Render)
}
fn collision_error(_error: CollisionQueryError) -> PlatformError {
    invalid_error(Operation::Input)
}
fn dropped_item_error(_error: DroppedItemError) -> PlatformError {
    invalid_error(Operation::Input)
}
fn enqueue_gameplay_button_changes<const CAPACITY: usize>(
    stream: &mut ActionStream<CAPACITY>,
    previous: &mut [bool; 4],
    current: [bool; 4],
    sprint_requested: bool,
    current_tick: u64,
) -> PlatformResult<()> {
    let changes = previous
        .iter()
        .zip(current)
        .filter(|(before, after)| **before != *after)
        .count()
        + usize::from(sprint_requested);
    if changes > stream.capacity().saturating_sub(stream.len()) {
        return Err(core_action_error(ActionStreamError::Full));
    }

    for (index, (before, after)) in previous.iter_mut().zip(current).enumerate() {
        if *before == after {
            continue;
        }
        let button = match index {
            0 => SemanticButton::Jump,
            1 => SemanticButton::Sneak,
            2 => SemanticButton::Attack,
            3 => SemanticButton::Use,
            _ => return Err(invalid_error(Operation::Input)),
        };
        stream
            .enqueue_next_tick(
                current_tick,
                InputAction::SetButton {
                    button,
                    pressed: after,
                },
            )
            .map_err(core_action_error)?;
        *before = after;
    }
    if sprint_requested {
        stream
            .enqueue_next_tick(current_tick, InputAction::SprintRequest)
            .map_err(core_action_error)?;
    }
    Ok(())
}

fn schedule_loaded_fluid_ticks(
    queue: &mut FluidTickQueue,
    saved_ticks: &[LegacyScheduledBlockTick],
    current_tick: u64,
) -> PlatformResult<()> {
    if saved_ticks.len() > FluidTickQueue::CAPACITY {
        return Err(fluid_queue_error(
            rustcraft_core::fluids::FluidQueueError::Full,
        ));
    }
    let mut requests = Vec::new();
    requests
        .try_reserve_exact(saved_ticks.len())
        .map_err(|_| allocation_error())?;
    for saved in saved_ticks {
        let delay = u64::try_from(saved.delay.max(0)).map_err(|_| invalid_error(Operation::Clock))?;
        let due_tick = current_tick
            .checked_add(delay)
            .ok_or_else(|| invalid_error(Operation::Clock))?;
        requests.push(FluidTickRequest::new(
            saved.position,
            u16::try_from(saved.block_id).map_err(|_| invalid_error(Operation::Read))?,
            due_tick,
            saved.priority,
        ));
    }
    queue.schedule_batch(&requests).map_err(fluid_queue_error)?;
    Ok(())
}

fn pending_fluid_ticks_for_chunk(
    queue: &FluidTickQueue,
    chunk_position: ChunkPos,
    current_tick: u64,
) -> PlatformResult<Vec<LegacyScheduledBlockTick>> {
    let mut ticks = Vec::new();
    let matching = queue
        .iter()
        .filter(|tick| tick.position.chunk() == chunk_position);
    for tick in matching {
        ticks
            .try_reserve(1)
            .map_err(|_| allocation_error())?;
        let remaining = tick.due_tick.saturating_sub(current_tick);
        ticks.push(LegacyScheduledBlockTick {
            block_id: i32::from(tick.block_id),
            position: tick.position,
            delay: i32::try_from(remaining).map_err(|_| invalid_error(Operation::Clock))?,
            priority: tick.priority,
        });
    }
    Ok(ticks)
}

fn fluid_queue_error(error: rustcraft_core::fluids::FluidQueueError) -> PlatformError {
    let kind = match error {
        rustcraft_core::fluids::FluidQueueError::AllocationFailed
        | rustcraft_core::fluids::FluidQueueError::Full => ErrorKind::BudgetExceeded,
        rustcraft_core::fluids::FluidQueueError::SequenceOverflow => ErrorKind::Overflow,
        rustcraft_core::fluids::FluidQueueError::StaleTick => ErrorKind::InvalidValue,
    };
    PlatformError::new(Operation::Memory, kind, 0)
}

fn fluid_commit_error(error: FluidCommitError) -> PlatformError {
    match error {
        FluidCommitError::Queue(error) => fluid_queue_error(error),
        FluidCommitError::Chunk(error) => chunk_error(error),
    }
}

fn fluid_flow_error(error: FlowError) -> PlatformError {
    let kind = match error {
        FlowError::MissingChunk | FlowError::InvalidSource => ErrorKind::InvalidValue,
        FlowError::CoordinateOverflow => ErrorKind::Overflow,
    };
    PlatformError::new(Operation::Render, kind, 0)
}

fn core_action_error(error: ActionStreamError) -> PlatformError {
    let kind = match error {
        ActionStreamError::Full => rustcraft_platform_api::ErrorKind::BudgetExceeded,
        ActionStreamError::TickOverflow => rustcraft_platform_api::ErrorKind::Overflow,
        ActionStreamError::InvalidTick
        | ActionStreamError::TickOrder
        | ActionStreamError::SequenceExhausted => rustcraft_platform_api::ErrorKind::InvalidValue,
    };
    PlatformError::new(Operation::Input, kind, 0)
}

fn button_input_error(_error: rustcraft_core::TickButtonInputError) -> PlatformError {
    PlatformError::new(
        Operation::Input,
        rustcraft_platform_api::ErrorKind::BudgetExceeded,
        0,
    )
}

fn player_error(_error: PlayerError) -> PlatformError {
    invalid_error(Operation::Input)
}

fn terrain_error(_error: TerrainGenerationError) -> PlatformError {
    invalid_error(Operation::Memory)
}
fn tick_clock_error(_error: TickClockError) -> PlatformError {
    invalid_error(Operation::Clock)
}
fn allocation_error() -> PlatformError {
    PlatformError::new(
        Operation::Memory,
        rustcraft_platform_api::ErrorKind::BudgetExceeded,
        0,
    )
}
fn invalid_error(operation: Operation) -> PlatformError {
    PlatformError::new(
        operation,
        rustcraft_platform_api::ErrorKind::InvalidValue,
        0,
    )
}
