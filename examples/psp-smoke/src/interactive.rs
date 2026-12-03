//! Interactive, synthetic PSP hardware-test world. This deliberately reuses the
//! shared ChunkStore, chunk mesh, player, collision, and interaction systems.

use alloc::{boxed::Box, vec::Vec};
use core::{fmt, fmt::Write, mem::size_of};

use rustcraft_core::{
    ActionStream, ActionStreamError, InputAction, PlayerActionEdge, SemanticButton,
    TickButtonInput, TickClock, TickClockError,
    block_interaction::{
        PlayerInteractionAction, PlayerInteractionInput, SURVIVAL_BLOCK_REACH, break_chunk_block,
        place_chunk_block, player_interaction_tick,
    },
    blocks::BlockState,
    chunk_mesh::{ChunkMesh, ChunkMeshError},
    chunks::{
        BlockQuery, ChunkError, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig,
        GenerationOutcome,
    },
    debug_world::{ChunkBackedDebugScene, CollisionQueryError},
    math::{Aabb, DVec3},
    player::{PlayerController, PlayerError, PlayerInput},
    texture_atlas::{
        TEXTURE_ATLAS_BYTES, TEXTURE_ATLAS_HEIGHT, TEXTURE_ATLAS_WIDTH,
    },
    world::{BlockPos, ChunkPos},
};
use rustcraft_platform_api::{
    Buttons, Camera, Clock, Diagnostics, FrameMetrics, HeapAccounting, InputState, InputTracker,
    Lifecycle, LifecycleEvents, Matrix4, MeshData, MonotonicClock, OpenOptions, Operation,
    PlatformError, PlatformResult, RenderPass, RenderVertex, Renderer, SeekFrom, Storage,
    TextureData, TextureFormat,
    input_mapper::{ControllerMapper, InputContext},
    read_exact, write_all,
};
use rustcraft_platform_psp::{
    PspClock, PspDiagnostics, PspInput, PspLifecycle, PspRenderer, PspStorage,
};
use rustcraft_save_anvil::{RegionLimits, import_region_chunk};

const CHUNK_COUNT: usize = 9;
const SAVED_WORLD_MESHES: usize = 48;
const CHUNK_MESH_VERTEX_BUDGET: usize = 8192;
const RENDERER_MESHES: usize = SAVED_WORLD_MESHES + 2;
const RENDERER_VERTICES: usize = 8192;
const RENDERER_TEXTURE_BYTES: usize = TEXTURE_ATLAS_BYTES;
const COLLISION_SHAPES: usize = 256;
const METRIC_INTERVAL_MICROS: u64 = 1_000_000;
const LOG_INTERVAL_MICROS: u64 = 5_000_000;
const LOG_MAX_BYTES: u64 = 256 * 1024;
const LOG_PATH: &str = "ms0:/PSP/SAVEDATA/RUSTCFT1/DIAG.CSV";
const LOG_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RUSTCFT1";
const SAVED_REGION_PATH: &str = "ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/region/r.-1.-1.mca";
const TEXTURE_ATLAS_PATH: &str = "ms0:/PSP/SAVEDATA/RUSTCFT1/WORLD/atlas.rgba";
const BUILD_ID: &str = env!("RUSTCRAFT_BUILD_ID");
const STONE: BlockState = BlockState::from_raw(1);
const GAME_INPUT_QUEUE_CAPACITY: usize = 64;

type HardwareRenderer = PspRenderer<RENDERER_MESHES, RENDERER_VERTICES, 1, RENDERER_TEXTURE_BYTES>;

struct WorldMesh {
    handle: rustcraft_platform_api::MeshHandle,
    chunk: ChunkHandle,
    section_y: u8,
    vertices: usize,
    pass: RenderPass,
}

struct InteractiveWorld {
    chunks: ChunkStore,
    chunk_handles: Vec<ChunkHandle>,
    meshes: Vec<WorldMesh>,
}

impl InteractiveWorld {
    fn build_saved(storage: &mut PspStorage) -> PlatformResult<(Self, DVec3)> {
        let region_bytes = read_saved_region(storage)?;
        let positions = [
            ChunkPos::new(-25, -22),
            ChunkPos::new(-24, -22),
            ChunkPos::new(-23, -22),
            ChunkPos::new(-25, -21),
            ChunkPos::new(-24, -21),
            ChunkPos::new(-23, -21),
            ChunkPos::new(-25, -20),
            ChunkPos::new(-24, -20),
            ChunkPos::new(-23, -20),
        ];
        let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
            CHUNK_COUNT,
            CHUNK_COUNT * 16,
            CHUNK_COUNT * 16 * 8192,
            CHUNK_COUNT,
        ))
        .map_err(chunk_error)?;
        let mut chunk_handles = Vec::new();
        chunk_handles
            .try_reserve_exact(CHUNK_COUNT)
            .map_err(|_| allocation_error())?;
        for position in positions {
            let report = import_region_chunk(&region_bytes, position, &mut chunks)
                .map_err(|_| invalid_error(Operation::Read))?;
            chunks
                .advance_lifecycle(report.handle, ChunkLifecycle::MeshPending)
                .map_err(chunk_error)?;
            chunks
                .advance_lifecycle(report.handle, ChunkLifecycle::Ready)
                .map_err(chunk_error)?;
            chunk_handles.push(report.handle);
        }
        drop(region_bytes);

        let spawn = find_saved_world_spawn(&chunks)?;
        let mut meshes = Vec::new();
        meshes
            .try_reserve_exact(SAVED_WORLD_MESHES)
            .map_err(|_| allocation_error())?;
        Ok((
            Self {
                chunks,
                chunk_handles,
                meshes,
            },
            spawn,
        ))
    }

    fn build_synthetic() -> PlatformResult<Self> {
        let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
            CHUNK_COUNT,
            CHUNK_COUNT,
            2 * 1024 * 1024,
            CHUNK_COUNT,
        ))
        .map_err(chunk_error)?;
        let mut chunk_handles = Vec::new();
        chunk_handles
            .try_reserve_exact(CHUNK_COUNT)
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
        for _ in 0..CHUNK_COUNT {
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
        })
    }

    fn upload_meshes(
        &mut self,
        renderer: &mut HardwareRenderer,
        texture: rustcraft_platform_api::TextureHandle,
    ) -> PlatformResult<()> {
        for mesh in &self.meshes {
            renderer.release_mesh(mesh.handle)?;
        }
        self.meshes.clear();

        for &chunk in &self.chunk_handles {
            for section_y in 0..16 {
                if self
                    .chunks
                    .section_storage_kind(chunk, section_y)
                    .map_err(chunk_error)?
                    .is_none()
                {
                    continue;
                }
                let mesh =
                    ChunkMesh::build(&self.chunks, chunk, section_y, CHUNK_MESH_VERTEX_BUDGET)
                        .map_err(mesh_error)?;
                for (source_vertices, pass) in [
                    (mesh.vertices(), RenderPass::Opaque),
                    (mesh.cutout_vertices(), RenderPass::Cutout),
                ] {
                    if source_vertices.is_empty() {
                        continue;
                    }
                    if self.meshes.len() == SAVED_WORLD_MESHES {
                        return Err(allocation_error());
                    }
                    let mut vertices = Vec::new();
                    vertices
                        .try_reserve_exact(source_vertices.len())
                        .map_err(|_| allocation_error())?;
                    vertices.extend(source_vertices.iter().map(|vertex| {
                        RenderVertex::new(
                            vertex.texture.atlas_uv(vertex.uv),
                            vertex.color,
                            vertex.position,
                        )
                    }));
                    let vertex_count = vertices.len();
                    let data = MeshData::new(&vertices, Some(texture), pass)?;
                    let handle = renderer.upload_mesh(data)?;
                    self.meshes.push(WorldMesh {
                        handle,
                        chunk,
                        section_y,
                        vertices: vertex_count,
                        pass,
                    });
                }
            }
        }
        Ok(())
    }

    fn vertex_count(&self) -> usize {
        self.meshes.iter().map(|mesh| mesh.vertices).sum()
    }
}

fn read_saved_region(storage: &mut PspStorage) -> PlatformResult<Vec<u8>> {
    let file = storage.open(SAVED_REGION_PATH, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length < 8192 || length > RegionLimits::DEFAULT.max_file_bytes as u64 {
            return Err(invalid_error(Operation::Read));
        }
        storage.seek(file, 0, SeekFrom::Start)?;
        let length = usize::try_from(length).map_err(|_| invalid_error(Operation::Read))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| allocation_error())?;
        bytes.resize(length, 0);
        read_exact(storage, file, &mut bytes)?;
        Ok(bytes)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Ok(bytes), Ok(())) => Ok(bytes),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}

fn find_saved_world_spawn(chunks: &ChunkStore) -> PlatformResult<DVec3> {
    const CENTER_X: i32 = -384;
    const CENTER_Z: i32 = -336;
    for radius in 0..=16_i32 {
        for offset_z in -radius..=radius {
            for offset_x in -radius..=radius {
                if offset_x.abs().max(offset_z.abs()) != radius {
                    continue;
                }
                let x = CENTER_X + offset_x;
                let z = CENTER_Z + offset_z;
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
    let mut storage = PspStorage;
    let mut log = SessionLog::open(&mut storage);
    let result = run_loop(&mut storage, &mut log);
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

fn run_loop(storage: &mut PspStorage, log: &mut SessionLog) -> PlatformResult<()> {
    let mut heap = HeapAccounting::new(12 * 1024 * 1024);
    let startup_memory = memory_snapshot(&heap)?;
    let mut clock = MonotonicClock::new(PspClock);
    let started = clock.now_micros()?;
    log.line(
        storage,
        format_args!(
            "session,build={},config=interactive_saved_3x3,profile=1.5.2-target,firmware=0x{:08x},model=not_exposed,started_us={},free_ram={},largest_block={},edram={}",
            BUILD_ID,
            unsafe { psp::sys::sceKernelDevkitVersion() },
            started,
            startup_memory.free_user_ram,
            startup_memory.largest_contiguous_user_ram,
            startup_memory.vram_capacity
        ),
    );
    log.line(
        storage,
        "controls,nub=move,L_R=horizontal_look,dpad_up_down=vertical_look,dpad_left_right=hotbar,cross=use_place,circle=attack_mine,square=sneak,triangle=jump,L_R_chord=inventory_drop,select=quick_actions,start=pause,HOME=system_exit,chord_window_us=80000",
    );

    let mut initial_diagnostics = PspDiagnostics::new(&heap);
    let initial_memory = initial_diagnostics.memory_snapshot()?;
    let mut stats = RuntimeStats::new(started, initial_memory);
    let (mut world, saved_spawn) = InteractiveWorld::build_saved(storage)?;
    let mut renderer = Box::try_new(HardwareRenderer::new()?).map_err(|_| allocation_error())?;
    let renderer_bytes = size_of::<HardwareRenderer>() as u64;
    let mut texture_pixels = AlignedTexture([0; RENDERER_TEXTURE_BYTES]);
    read_original_atlas(storage, &mut texture_pixels.0)?;
    let texture = renderer.upload_texture(TextureData::new(
        TEXTURE_ATLAS_WIDTH,
        TEXTURE_ATLAS_HEIGHT,
        TEXTURE_ATLAS_WIDTH,
        TextureFormat::Rgba8888,
        &texture_pixels.0,
    )?)?;
    world.upload_meshes(&mut renderer, texture)?;
    let selection_vertices = selection_mesh_vertices()?;
    let selection_mesh = renderer.upload_mesh(MeshData::new(
        &selection_vertices,
        None,
        RenderPass::Cutout,
    )?)?;
    let hud_vertices = build_hud_vertices(&default_hud()?)?;
    let mut hud_mesh =
        renderer.upload_mesh(MeshData::new(&hud_vertices, None, RenderPass::Cutout)?)?;
    heap.reserve(
        renderer_bytes
            .checked_add(world.chunks.section_bytes() as u64)
            .ok_or_else(|| invalid_error(Operation::Heap))?,
    )?;
    stats.observe_memory(memory_snapshot(&heap)?);
    let mut tick_clock = TickClock::new();
    tick_clock
        .advance_to(started, 0)
        .map_err(tick_clock_error)?;
    let mut input = InputTracker::new(PspInput::initialize()?);
    let mut lifecycle = PspLifecycle::register()?;
    let mut player =
        PlayerController::new_with_vertical_state(saved_spawn, 0.0, true).map_err(player_error)?;
    let mut collision_buffer = [Aabb::EMPTY; COLLISION_SHAPES];
    let mut target = None;
    let mut show_diagnostics = true;
    let mut quick_actions_open = false;
    let mut pause_open = false;
    let mut controller = ControllerMapper::default();
    let mut action_stream = ActionStream::<GAME_INPUT_QUEUE_CAPACITY>::new();
    let mut button_state = TickButtonInput::<GAME_INPUT_QUEUE_CAPACITY>::new();
    let mut previous_gameplay_buttons = [false; 4];
    let mut world_dirty = false;
    let mut start_held_since = None;
    let mut exit_requested = false;
    let mut update_hud = true;
    let mut last_hud_update = started;
    let mut frame_metrics = FrameMetrics::default();
    let mut last_frame_started = started;
    let mut previous_held = Buttons::NONE;

    psp::dprintln!(
        "RUSTCRAFT_INTERACTIVE_READY chunks={} sections={} vertices={} log={}",
        world.chunks.resident_chunk_count(),
        world.chunks.section_count(),
        world.vertex_count(),
        LOG_PATH
    );

    while !exit_requested {
        let events = lifecycle.poll_events()?;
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
        let mapped = controller.update(input_state, now);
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

        if pause_open || quick_actions_open {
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
            log.line(
                storage,
                format_args!("hotbar_selected,slot={}", mapped.hotbar_slot + 1),
            );
        }
        if mapped.inventory_toggle {
            log.line(
                storage,
                "input_action,action=inventory_toggle,applied=false,reason=inventory_not_in_test_build",
            );
        }
        if mapped.drop_one || mapped.drop_stack {
            log.line(
                storage,
                format_args!(
                    "input_action,action={},applied=false,reason=no_inventory_stack",
                    if mapped.drop_one {
                        "drop_one"
                    } else {
                        "drop_stack"
                    }
                ),
            );
        }
        let tick_progress = if pause_open || quick_actions_open {
            tick_clock.resync_after_suspend(now);
            rustcraft_core::TickProgress {
                first_tick: None,
                executed_ticks: 0,
                backlog_micros: 0,
            }
        } else {
            tick_clock.advance_to(now, 4).map_err(tick_clock_error)?
        };
        stats.ticks_in_window = stats
            .ticks_in_window
            .saturating_add(tick_progress.executed_ticks);
        for tick_offset in 0..tick_progress.executed_ticks {
            let tick = tick_progress
                .first_tick
                .and_then(|first| first.checked_add(u64::from(tick_offset)))
                .ok_or_else(|| invalid_error(Operation::Clock))?;
            if pause_open || quick_actions_open {
                continue;
            }
            button_state.begin_tick();
            while let Some(event) = action_stream.pop_due(tick) {
                button_state
                    .apply(event.action)
                    .map_err(button_input_error)?;
            }
            let player_input = PlayerInput::new(
                mapped.move_forward,
                mapped.move_strafe,
                mapped.look_yaw_per_tick,
                mapped.look_pitch_per_tick,
            )
            .with_jump(button_state.jump_requested())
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
            let count = ChunkBackedDebugScene::collision_shapes_in_chunk_store(
                &world.chunks,
                query,
                &mut collision_buffer,
            )
            .map_err(collision_error)?;
            player
                .tick_with_movement_physics(player_input, &collision_buffer[..count])
                .map_err(player_error)?;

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
                let interaction =
                    player_interaction_tick(&world.chunks, &player, action, SURVIVAL_BLOCK_REACH);
                match interaction {
                    Ok(resolved) => {
                        target = resolved.target;
                        match resolved.action {
                            PlayerInteractionAction::Attack(hit) => {
                                match break_chunk_block(&mut world.chunks, hit) {
                                    Ok(()) => {
                                        world_dirty = true;
                                        update_hud = true;
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_broken,tick={tick},x={},y={},z={}",
                                                hit.block.x, hit.block.y, hit.block.z
                                            ),
                                        );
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
                                match place_chunk_block(&mut world.chunks, hit, STONE) {
                                    Ok(position) => {
                                        world_dirty = true;
                                        update_hud = true;
                                        log.line(
                                            storage,
                                            format_args!(
                                                "block_placed,tick={tick},x={},y={},z={}",
                                                position.x, position.y, position.z
                                            ),
                                        );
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
        }

        let new_total = renderer_bytes + world.chunks.section_bytes() as u64;
        let accounted = heap.current_bytes();
        if new_total > accounted {
            heap.reserve(new_total - accounted)?;
            stats.observe_memory(memory_snapshot(&heap)?);
        } else if new_total < accounted {
            heap.release(accounted - new_total)?;
            stats.observe_memory(memory_snapshot(&heap)?);
        }
        if world_dirty {
            world.upload_meshes(&mut renderer, texture)?;
            world_dirty = false;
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
        if update_hud {
            let hud = make_hud(
                show_diagnostics,
                quick_actions_open,
                pause_open,
                mapped.hotbar_slot,
                &stats,
                &player,
                &world,
                &input_state,
                tick_clock.tick_index(),
                renderer.framebuffer_layout().total_bytes(),
                renderer.framebuffer_layout().remaining_bytes(),
                heap.peak_bytes(),
                unsafe { psp::sys::scePowerGetCpuClockFrequencyInt() },
            )?;
            let hud_vertices = build_hud_vertices(&hud)?;
            renderer.release_mesh(hud_mesh)?;
            hud_mesh =
                renderer.upload_mesh(MeshData::new(&hud_vertices, None, RenderPass::Cutout)?)?;
            last_hud_update = now;
            update_hud = false;
        }
        let hud_transform = hud_model(&player_view)?;
        renderer.begin_frame(&camera, rgba(119, 171, 221, 255))?;
        for pass in [RenderPass::Opaque, RenderPass::Cutout] {
            for mesh in world.meshes.iter().filter(|mesh| mesh.pass == pass) {
                let chunk_position = world
                    .chunks
                    .position(mesh.chunk)
                    .map_err(|_| invalid_error(Operation::Render))?;
                let chunk_origin = chunk_position
                    .block_origin()
                    .map_err(|_| invalid_error(Operation::Render))?;
                let transform = Matrix4::translation(
                    (i64::from(chunk_origin.x) - i64::from(player_view.render_origin.x)) as f32,
                    (i64::from(chunk_origin.y + i32::from(mesh.section_y) * 16)
                        - i64::from(player_view.render_origin.y)) as f32,
                    (i64::from(chunk_origin.z) - i64::from(player_view.render_origin.z)) as f32,
                )?;
                renderer.draw_mesh(mesh.handle, &transform)?;
            }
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
        renderer.draw_mesh(hud_mesh, &hud_transform)?;

        let frame_started = last_frame_started;
        frame_metrics = renderer.submit_frame()?;
        let frame_end = clock.now_micros()?;
        stats.frame_micros = frame_end.saturating_sub(frame_started);
        last_frame_started = frame_end;
        stats.frames_in_window = stats.frames_in_window.saturating_add(1);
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
                    renderer.framebuffer_layout().total_bytes(),
                    renderer.framebuffer_layout().remaining_bytes(),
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

fn make_hud(
    visible: bool,
    quick_actions_open: bool,
    pause_open: bool,
    hotbar_slot: u8,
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
    if !visible {
        text.push(format_args!("RUSTCRAFT PSP 152"))?;
        text.push(format_args!("SELECT QUICK START PAUSE"))?;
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
    text.push(format_args!(
        "SLOT {}/9 INPUT {}",
        hotbar_slot + 1,
        input_label(input.held)
    ))?;
    text.push(format_args!("BUILD {}", BUILD_ID))?;
    Ok(text)
}

fn default_hud() -> PlatformResult<HudText> {
    let mut text = HudText::new();
    text.push(format_args!("RUSTCRAFT PSP 152"))?;
    text.push(format_args!("SELECT QUICK START PAUSE"))?;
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
        "QUICK ACTIONS"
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
    let mut vertices = Vec::new();
    vertices
        .try_reserve_exact(8192)
        .map_err(|_| allocation_error())?;
    let max_chars = text.lengths[..text.count]
        .iter()
        .copied()
        .max()
        .unwrap_or(0) as usize;
    let width = (max_chars * 8 + 16).min(460) as f32;
    let height = (text.count * 12 + 16) as f32;
    append_rect(
        &mut vertices,
        4.0,
        -4.0,
        width,
        height,
        0.012,
        rgba(24, 31, 42, 236),
    );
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
                    let y = 8.0 + line_index as f32 * 12.0 + row as f32 * 2.0;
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
    // Center crosshair is screen-space and remains visible when no block is targeted.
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

#[repr(align(16))]
struct AlignedTexture([u8; RENDERER_TEXTURE_BYTES]);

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
        match storage.open_dir(LOG_DIRECTORY) {
            Ok(directory) => {
                if let Err(error) = storage.close_dir(directory) {
                    psp::dprintln!(
                        "RUSTCRAFT_LOG_DIRECTORY_CLOSE_ERROR kind={:?} code={:#x}",
                        error.kind,
                        error.code as u32
                    );
                }
            }
            Err(_) if storage.create_dir(LOG_DIRECTORY).is_ok() => {}
            Err(error) => {
                psp::dprintln!(
                    "RUSTCRAFT_LOG_UNAVAILABLE directory={} kind={:?} code={:#x}",
                    LOG_DIRECTORY,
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
fn mesh_error(_error: ChunkMeshError) -> PlatformError {
    invalid_error(Operation::Render)
}
fn collision_error(_error: CollisionQueryError) -> PlatformError {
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
