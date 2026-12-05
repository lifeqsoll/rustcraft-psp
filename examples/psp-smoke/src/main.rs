#![no_std]
#![no_main]
#![cfg_attr(feature = "interactive", feature(allocator_api))]
#![cfg_attr(feature = "interactive", allow(dead_code))]

extern crate alloc;

psp::module!("rustcraft_smoke", 1, 0);

#[cfg(feature = "interactive")]
mod interactive;
#[cfg(feature = "interactive")]
mod mesh_edit_queue;
#[cfg(feature = "interactive")]
mod render_layer_mode;

use rustcraft_core::{
    ActionStream, ActionStreamError, InputAction, SemanticButton, TICK_DURATION_MICROS, TickClock,
    TickClockError, TickProgress,
    block_interaction::{PlayerInteractionAction, PlayerInteractionInput, SURVIVAL_BLOCK_REACH},
    debug_world::{
        ChunkBackedDebugScene, MeshBuildError, SYNTHETIC_STONE, SyntheticFlatWorld, WorldMesh,
        break_block, place_adjacent, select_block,
    },
    java_compat::{d01_random_replay_digest, d01_semantics_replay_digest},
    math::{Aabb, DVec3, Ray, RayError},
    player::{PlayerController, PlayerError, PlayerInput, normalize_analog_axis},
    world::BlockPos,
};
use rustcraft_platform_api::{
    Audio, AudioChannels, Buttons, Camera, Clock, Diagnostics, DirectoryEntry, ErrorKind,
    FrameMetrics, HeapAccounting, InputState, InputTracker, Lifecycle, LifecycleEvents, Matrix4,
    MeshData, MonotonicClock, OpenOptions, Operation, Pcm16Block, PlatformError, PlatformResult,
    RenderPass, RenderVertex, Renderer, SeekFrom, Storage, TextureData, TextureFormat, read_exact,
    write_all,
};
use rustcraft_platform_psp::{
    PspAudio, PspClock, PspDiagnostics, PspInput, PspLifecycle, PspRenderer, PspStorage,
};

const DIAGNOSTIC_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A04";
const TEMP_FILE: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A04/platform-probe.tmp";
const FINAL_FILE: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A04/platform-probe.bin";
const FINAL_NAME: &[u8] = b"platform-probe.bin";
const PROBE: &[u8] = b"RustCraft PSP A04 platform probe\n";
const PASS_MARKER: &[u8] = b"A04_DIAGNOSTIC_PASS\n";
const B03_PASS_MARKER: &[u8] = b"B03_DIAGNOSTIC_PASS\n";
const D01_PASS_MARKER: &[u8] = b"D01_DIAGNOSTIC_PASS\n";
const B03_CHUNK_SCENE_PASS_MARKER: &[u8] = b"B03_CHUNK_SCENE_PASS\n";
const B03_PLAYER_PASS_MARKER: &[u8] = b"B03_PLAYER_PASS\n";
const B03_COLLISION_PASS_MARKER: &[u8] = b"B03_COLLISION_PASS\n";
const B03_VERTICAL_PASS_MARKER: &[u8] = b"B03_VERTICAL_PASS\n";
const B03_WALK_PASS_MARKER: &[u8] = b"B03_WALK_PASS\n";
const B03_INTERACTION_PASS_MARKER: &[u8] = b"B03_INTERACTION_PASS\n";
const B03_PLAYER_INPUT_PASS_MARKER: &[u8] = b"B03_PLAYER_INPUT_PASS\n";
const B03_WORLD_LOOP_PASS_MARKER: &[u8] = b"B03_WORLD_LOOP_PASS\n";
const CORE_RECORD_MAGIC: &[u8; 8] = b"B01MET1\0";
const B03_RECORD_MAGIC: &[u8; 8] = b"B03MET1\0";
const D01_RANDOM_EXPECTED: u64 = 0x18f3_b04f_5852_141b;
const D01_SEMANTICS_EXPECTED: u64 = 0x0fa6_b909_8f9a_7033;
const B03_VERTEX_BUDGET: usize = 640;
const RUN_WINDOW_MICROS: u64 = 10_000_000;
const AUDIO_TEST_FRAMES: usize = 2048;
const AUDIO_TEST_BLOCKS: usize = 11;

fn psp_main() {
    #[cfg(all(feature = "interactive", feature = "render-diagnostic"))]
    {
        psp::dprintln!("RustCraft PSP renderer diagnostic start");
        if let Err(error) = interactive::run_render_diagnostic() {
            psp::dprintln!(
                "RUSTCRAFT_RENDER_DIAGNOSTIC_ERROR operation={:?} kind={:?} code={:#x}",
                error.operation,
                error.kind,
                error.code as u32
            );
        }
    }

    #[cfg(all(feature = "interactive", not(feature = "render-diagnostic")))]
    {
        if cfg!(feature = "generated-world") {
            psp::dprintln!("RustCraft PSP Creative Sandbox start");
        } else {
            psp::dprintln!("RustCraft PSP interactive hardware test start");
        }
        if let Err(error) = interactive::run() {
            psp::dprintln!(
                "RUSTCRAFT_INTERACTIVE_ERROR operation={:?} kind={:?} code={:#x}",
                error.operation,
                error.kind,
                error.code as u32
            );
        }
    }

    #[cfg(not(feature = "interactive"))]
    {
        psp::dprintln!("RustCraft PSP A04 GU/audio diagnostic start");
        match run_diagnostic() {
            Ok(()) => psp::dprintln!("A04_DIAGNOSTIC_PASS"),
            Err(error) => psp::dprintln!(
                "A04_DIAGNOSTIC_FAIL operation={:?} kind={:?} code={:#x}",
                error.operation,
                error.kind,
                error.code as u32
            ),
        }
    }
    // The scripted diagnostic remains finite; the interactive profile returns
    // only after HOME, an explicit Start hold, or a reported runtime failure.
    unsafe { psp::sys::sceKernelExitGame() };
}

fn run_diagnostic() -> PlatformResult<()> {
    let mut storage = PspStorage;
    let heap = HeapAccounting::new(8 * 1024 * 1024);
    let mut diagnostics = PspDiagnostics::new(&heap);
    let memory = diagnostics.memory_snapshot()?;
    psp::dprintln!(
        "A04_MEMORY free_ram={} largest_ram={} vram={} managed_heap={}",
        memory.free_user_ram,
        memory.largest_contiguous_user_ram,
        memory.vram_capacity,
        memory.tracked_heap_bytes
    );
    let d01_record = prepare_d01_record()?;

    let mut clock = MonotonicClock::new(PspClock);
    let started = clock.now_micros()?;
    let mut tick_clock = TickClock::new();
    tick_clock
        .advance_to(started, 0)
        .map_err(core_clock_error)?;
    let mut core_actions = ActionStream::<2>::new();
    core_actions
        .enqueue(
            1,
            InputAction::SetButton {
                button: SemanticButton::Jump,
                pressed: true,
            },
        )
        .map_err(core_action_error)?;
    let mut core_actions_processed = 0_u32;
    let mut interaction_actions = ActionStream::<64>::new();
    let mut interaction_actions_processed = 0_u32;
    let mut input = InputTracker::new(PspInput::initialize()?);
    let mut player =
        PlayerController::new(DVec3::new(6.5, 2.6200000047683716, 7.5)).map_err(player_error)?;
    let mut lifecycle = PspLifecycle::register()?;

    let mut renderer = PspRenderer::<4, B03_VERTEX_BUDGET, 1, 1024>::new()?;
    let mut diagnostic_pixels = AlignedPixels([0; 16 * 16 * 4]);
    for y in 0..16 {
        for x in 0..16 {
            let shade = if (x / 4 + y / 4) % 2 == 0 { 0xd8 } else { 0x58 };
            let offset = (y * 16 + x) * 4;
            diagnostic_pixels.0[offset..offset + 4].copy_from_slice(&[shade, shade, shade, 0xff]);
        }
    }
    let texture = renderer.upload_texture(TextureData::new(
        16,
        16,
        16,
        TextureFormat::Rgba8888,
        &diagnostic_pixels.0,
    )?)?;
    let triangle_vertices = triangle_vertices();
    let triangle =
        renderer.upload_mesh(MeshData::new(&triangle_vertices, None, RenderPass::Opaque)?)?;
    let cube_vertices = cube_vertices();
    let cube = renderer.upload_mesh(MeshData::new(
        &cube_vertices,
        Some(texture),
        RenderPass::Opaque,
    )?)?;
    let (world_mesh, b03_record) = prepare_b03_mesh(&mut renderer)?;
    let mut chunk_scene = ChunkBackedDebugScene::build().map_err(chunk_scene_error)?;
    let mut collision_shape_buffer = [Aabb::EMPTY; 8];
    verify_chunk_collision_path(&chunk_scene, &mut collision_shape_buffer)?;
    verify_chunk_vertical_path(&chunk_scene, &mut collision_shape_buffer)?;
    verify_chunk_walk_path(&chunk_scene, &mut collision_shape_buffer)?;
    verify_chunk_interaction_path(&mut chunk_scene)?;
    verify_player_interaction_path(&chunk_scene)?;
    let initial_chunk_scene_record = chunk_scene.record().map_err(chunk_scene_error)?;
    let mut chunk_scene_record = initial_chunk_scene_record;
    let mut chunk_scene_mesh = upload_chunk_scene(&mut renderer, &chunk_scene)?;

    let mut audio = PspAudio::new()?;
    let mut tone = [0_i16; AUDIO_TEST_FRAMES * 2];
    for frame in 0..AUDIO_TEST_FRAMES {
        let sample = if frame % 32 < 16 { 3_000 } else { -3_000 };
        tone[frame * 2] = sample;
        tone[frame * 2 + 1] = sample;
    }
    let tone_block = Pcm16Block::new(44_100, AudioChannels::Stereo, &tone)?;
    for _ in 0..AUDIO_TEST_BLOCKS {
        audio.queue_pcm(tone_block)?;
    }
    psp::dprintln!(
        "A04_AUDIO_PASS sample_rate=44100 channels=2 frames={} blocks={} duration_ms=510 synthetic_tone",
        AUDIO_TEST_FRAMES,
        AUDIO_TEST_BLOCKS
    );

    if storage.open_dir(DIAGNOSTIC_DIRECTORY).is_err() {
        storage.create_dir(DIAGNOSTIC_DIRECTORY)?;
    }
    let directory = storage.open_dir(DIAGNOSTIC_DIRECTORY)?;
    storage.close_dir(directory)?;
    remove_if_present(&mut storage, TEMP_FILE)?;
    remove_if_present(&mut storage, FINAL_FILE)?;

    let file = storage.open(
        TEMP_FILE,
        OpenOptions {
            create: true,
            truncate: true,
            ..OpenOptions::READ_WRITE
        },
    )?;
    let setup_result = (|| {
        write_all(&mut storage, file, PROBE)?;
        let mut memory_record = [0; 32];
        for (chunk, value) in memory_record.chunks_exact_mut(8).zip([
            memory.free_user_ram,
            memory.largest_contiguous_user_ram,
            memory.vram_capacity,
            memory.tracked_heap_bytes,
        ]) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        write_all(&mut storage, file, &memory_record)?;
        storage.seek(file, 0, SeekFrom::Start)?;
        let mut readback = [0; PROBE.len()];
        read_exact(&mut storage, file, &mut readback)?;
        if readback != PROBE {
            return Err(PlatformError::new(
                Operation::Read,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        storage.flush(file)
    })();
    if let Err(error) = setup_result {
        let _ = storage.close(file);
        return Err(error);
    }
    storage.close(file)?;
    storage.rename(TEMP_FILE, FINAL_FILE)?;

    let directory = storage.open_dir(DIAGNOSTIC_DIRECTORY)?;
    let listing_result = (|| {
        let mut found = false;
        let mut entry = DirectoryEntry::default();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                break;
            }
            if entry.name() == FINAL_NAME {
                if entry.is_directory || entry.size_bytes != (PROBE.len() + 32) as u64 {
                    return Err(PlatformError::new(
                        Operation::ReadDirectory,
                        ErrorKind::InvalidValue,
                        0,
                    ));
                }
                found = true;
            }
        }
        Ok(found)
    })();
    let close_directory_result = storage.close_dir(directory);
    let found = listing_result?;
    close_directory_result?;
    if !found {
        return Err(PlatformError::new(
            Operation::ReadDirectory,
            ErrorKind::InvalidValue,
            0,
        ));
    }

    let file = storage.open(FINAL_FILE, OpenOptions::READ_WRITE)?;
    let renamed_file_result = (|| {
        storage.seek(file, 0, SeekFrom::Start)?;
        let mut readback = [0; PROBE.len()];
        read_exact(&mut storage, file, &mut readback)?;
        if readback != PROBE {
            return Err(PlatformError::new(
                Operation::Read,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        let end = storage.seek(file, 0, SeekFrom::End)?;
        if end != (PROBE.len() + 32) as u64 {
            return Err(PlatformError::new(
                Operation::Seek,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        Ok(())
    })();
    if let Err(error) = renamed_file_result {
        let _ = storage.close(file);
        return Err(error);
    }
    psp::dprintln!("A04_STORAGE_PASS read_write_seek_flush_directory_rename");

    let mut frame_metrics = FrameMetrics::default();
    let mut lifecycle_stage: &[u8] = b"camera";
    let lifecycle_result = (|| {
        lifecycle_stage = b"camera";
        let camera = Camera::new(
            70.0,
            480.0 / 272.0,
            0.1,
            100.0,
            [0.18, 0.20, 0.0],
            [0.0, 0.0, -3.0],
            [0.0, 1.0, 0.0],
        )?;
        let identity = Matrix4::identity();
        let cube_transform = cube_model();
        loop {
            lifecycle_stage = b"lifecycle";
            let events = lifecycle.poll_events()?;
            if events.contains(LifecycleEvents::SUSPENDED) {
                storage.flush(file)?;
                psp::dprintln!("A04_LIFECYCLE_SUSPEND_FLUSHED");
            }
            if events.contains(LifecycleEvents::RESUMED) {
                tick_clock.resync_after_suspend(clock.now_micros()?);
                psp::dprintln!("A04_LIFECYCLE_RESUMED");
            }
            if events.contains(LifecycleEvents::EXIT_REQUESTED) {
                psp::dprintln!("A04_LIFECYCLE_EXIT_REQUESTED");
                break;
            }

            lifecycle_stage = b"draw";
            renderer.begin_frame(&camera, rgba(112, 163, 213, 255))?;
            renderer.draw_mesh(triangle, &identity)?;
            renderer.draw_mesh(cube, &cube_transform)?;
            frame_metrics = renderer.submit_frame()?;
            if frame_metrics.frame_count() % 60 == 0 {
                psp::dprintln!(
                    "A04_FRAME_METRICS frames={} avg_us={:?} worst_us={}",
                    frame_metrics.frame_count(),
                    frame_metrics.average_frame_micros(),
                    frame_metrics.worst_frame_micros()
                );
            }

            lifecycle_stage = b"input";
            let state = input.sample()?;
            if !state.pressed.is_empty() || !state.released.is_empty() {
                psp::dprintln!(
                    "A04_INPUT held={:#x} pressed={:#x} released={:#x} analog=({}, {})",
                    state.held.bits(),
                    state.pressed.bits(),
                    state.released.bits(),
                    state.analog_x,
                    state.analog_y
                );
            }
            let player_input = player_input_from_state(state);
            enqueue_player_interaction_edges(
                &mut interaction_actions,
                state,
                tick_clock.tick_index(),
            )?;

            lifecycle_stage = b"clock";
            let now = clock.now_micros()?;
            let tick_progress = tick_clock.advance_to(now, 4).map_err(core_clock_error)?;
            core_actions_processed += drain_core_actions(&mut core_actions, tick_progress);
            for tick_offset in 0..tick_progress.executed_ticks {
                let tick = tick_progress
                    .first_tick
                    .and_then(|first_tick| first_tick.checked_add(u64::from(tick_offset)))
                    .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::Overflow, 0))?;
                lifecycle_stage = b"vertical-sweep";
                let query = player
                    .swept_movement_collision_bounds(player_input)
                    .map_err(player_error)?;
                lifecycle_stage = b"vertical-query";
                let shape_count = chunk_scene
                    .collision_shapes_in(query, &mut collision_shape_buffer)
                    .map_err(collision_query_error)?;
                lifecycle_stage = b"vertical-tick";
                player
                    .tick_with_movement_physics(
                        player_input,
                        &collision_shape_buffer[..shape_count],
                    )
                    .map_err(player_error)?;
                interaction_actions_processed = interaction_actions_processed
                    .checked_add(drain_player_interaction_actions(
                        &mut interaction_actions,
                        tick,
                        &chunk_scene,
                        &player,
                    )?)
                    .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::Overflow, 0))?;
            }

            lifecycle_stage = b"player-world-render";
            let player_view = player.view().map_err(player_error)?;
            let player_camera = Camera::new(
                62.0,
                480.0 / 272.0,
                0.1,
                100.0,
                player_view.eye,
                player_view.target,
                player_view.up,
            )?;
            let mesh_origin = chunk_scene.mesh().origin();
            let scene_transform = Matrix4::translation(
                (i64::from(mesh_origin.x) - i64::from(player_view.render_origin.x)) as f32,
                (i64::from(mesh_origin.y) - i64::from(player_view.render_origin.y)) as f32,
                (i64::from(mesh_origin.z) - i64::from(player_view.render_origin.z)) as f32,
            )?;
            renderer.begin_frame(&player_camera, rgba(38, 56, 78, 255))?;
            renderer.draw_mesh(chunk_scene_mesh, &scene_transform)?;
            frame_metrics = renderer.submit_frame()?;

            if now.saturating_sub(started) >= RUN_WINDOW_MICROS {
                break;
            }
            // SAFETY: Wait briefly while keeping callback dispatch enabled.
            let delay = unsafe { psp::sys::sceKernelDelayThreadCB(16_000) };
            if delay < 0 {
                return Err(PlatformError::new(
                    Operation::Lifecycle,
                    ErrorKind::Backend,
                    delay,
                ));
            }
        }
        lifecycle_stage = b"after-loop";
        psp::dprintln!(
            "A04_GU_PASS width={} height={} stride={} front={} back={} depth={} bytes={} vram_remaining={}",
            renderer.framebuffer_layout().width(),
            renderer.framebuffer_layout().height(),
            renderer.framebuffer_layout().stride_pixels(),
            renderer.framebuffer_layout().front_color_offset(),
            renderer.framebuffer_layout().back_color_offset(),
            renderer.framebuffer_layout().depth_offset(),
            renderer.framebuffer_layout().total_bytes(),
            renderer.framebuffer_layout().remaining_bytes()
        );
        psp::dprintln!(
            "A04_RENDER_PASS frames={} average_us={:?} worst_us={}",
            frame_metrics.frame_count(),
            frame_metrics.average_frame_micros(),
            frame_metrics.worst_frame_micros()
        );
        psp::dprintln!(
            "B03_WORLD_LOOP_PASS ticks={} interaction_press_edges={} world_mesh={} player_camera=true",
            tick_clock.tick_index(),
            interaction_actions_processed,
            chunk_scene_record.vertex_count,
        );
        if core_actions_processed != 1
            || tick_clock.tick_index() == 0
            || player.tick_index() != tick_clock.tick_index()
        {
            return Err(PlatformError::new(
                Operation::Input,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        psp::dprintln!(
            "B01_CORE_PASS ticks={} actions={} backlog_us={}",
            tick_clock.tick_index(),
            core_actions_processed,
            tick_clock.backlog_micros()
        );
        let debug_camera = Camera::new(
            62.0,
            480.0 / 272.0,
            0.1,
            100.0,
            [0.0, 8.0, 12.0],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )?;
        let world_transform = Matrix4::translation(-4.0, 0.0, -4.0)?;
        renderer.begin_frame(&debug_camera, rgba(38, 56, 78, 255))?;
        renderer.draw_mesh(world_mesh, &world_transform)?;
        let b03_frame = renderer.submit_frame()?;
        if frame_metrics
            .frame_count()
            .checked_add(1)
            .is_none_or(|expected| b03_frame.frame_count() != expected)
        {
            return Err(PlatformError::new(
                Operation::Render,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        psp::dprintln!(
            "B03_RENDER_PASS vertices={} frames={} average_us={:?}",
            b03_record.vertex_count,
            b03_frame.frame_count(),
            b03_frame.average_frame_micros()
        );
        psp::dprintln!(
            "B03_WORLD_PASS revision={} initial_vertices={} placed_vertices={} final_vertices={} selected=({},{},{}) placed=({},{},{}) broken=({},{},{}) stale_mesh_rebuilt=true",
            b03_record.revision,
            b03_record.initial_vertices,
            b03_record.placed_vertices,
            b03_record.vertex_count,
            b03_record.selected.x,
            b03_record.selected.y,
            b03_record.selected.z,
            b03_record.placed.x,
            b03_record.placed.y,
            b03_record.placed.z,
            b03_record.broken.x,
            b03_record.broken.y,
            b03_record.broken.z,
        );
        lifecycle_stage = b"player-camera";
        let player_view = player.view().map_err(player_error)?;
        let player_camera = Camera::new(
            62.0,
            480.0 / 272.0,
            0.1,
            100.0,
            player_view.eye,
            player_view.target,
            player_view.up,
        )?;
        let mesh_origin = chunk_scene.mesh().origin();
        let chunk_scene_transform = Matrix4::translation(
            (i64::from(mesh_origin.x) - i64::from(player_view.render_origin.x)) as f32,
            (i64::from(mesh_origin.y) - i64::from(player_view.render_origin.y)) as f32,
            (i64::from(mesh_origin.z) - i64::from(player_view.render_origin.z)) as f32,
        )?;
        lifecycle_stage = b"chunk-camera-draw";
        renderer.begin_frame(&player_camera, rgba(38, 56, 78, 255))?;
        renderer.draw_mesh(chunk_scene_mesh, &chunk_scene_transform)?;
        let initial_chunk_scene_frame = renderer.submit_frame()?;
        let expected_frame = b03_frame
            .frame_count()
            .checked_add(1)
            .ok_or_else(|| PlatformError::new(Operation::Render, ErrorKind::Overflow, 0))?;
        if initial_chunk_scene_frame.frame_count() != expected_frame
            || initial_chunk_scene_record.lifecycle != rustcraft_core::chunks::ChunkLifecycle::Ready
            || initial_chunk_scene_record.mesh_stale
        {
            return Err(PlatformError::new(
                Operation::Render,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        psp::dprintln!(
            "B03_CHUNK_SCENE_INITIAL_PASS chunk=({}, {}) section={} lifecycle=Ready revision={} blocks={} vertices={} stale={} frames={}",
            initial_chunk_scene_record.chunk_position.x,
            initial_chunk_scene_record.chunk_position.z,
            initial_chunk_scene_record.section_y,
            initial_chunk_scene_record.block_revision,
            initial_chunk_scene_record.occupied_blocks,
            initial_chunk_scene_record.vertex_count,
            initial_chunk_scene_record.mesh_stale,
            initial_chunk_scene_frame.frame_count(),
        );

        if !chunk_scene
            .set_block(BlockPos::new(7, 2, 7), SYNTHETIC_STONE)
            .map_err(chunk_scene_error)?
            || !chunk_scene
                .refresh_mesh_if_stale()
                .map_err(chunk_scene_error)?
        {
            return Err(PlatformError::new(
                Operation::Render,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        // submit_frame waits for the GE fence, so the old renderer slot is no longer in use.
        renderer.release_mesh(chunk_scene_mesh)?;
        chunk_scene_mesh = upload_chunk_scene(&mut renderer, &chunk_scene)?;
        chunk_scene_record = chunk_scene.record().map_err(chunk_scene_error)?;
        renderer.begin_frame(&player_camera, rgba(38, 56, 78, 255))?;
        renderer.draw_mesh(chunk_scene_mesh, &chunk_scene_transform)?;
        let chunk_scene_frame = renderer.submit_frame()?;
        let expected_frame = initial_chunk_scene_frame
            .frame_count()
            .checked_add(1)
            .ok_or_else(|| PlatformError::new(Operation::Render, ErrorKind::Overflow, 0))?;
        if chunk_scene_frame.frame_count() != expected_frame
            || chunk_scene_record.lifecycle != rustcraft_core::chunks::ChunkLifecycle::Ready
            || initial_chunk_scene_record.block_revision.checked_add(1)
                != Some(chunk_scene_record.block_revision)
            || chunk_scene_record.occupied_blocks != 11
            || chunk_scene_record.vertex_count != 174
            || chunk_scene_record.mesh_stale
        {
            return Err(PlatformError::new(
                Operation::Render,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        psp::dprintln!(
            "B03_CHUNK_SCENE_PASS revision={} blocks={} vertices={} stale=false rebuilt_stale_mesh=true old_handle_released_after_fence=true frames={} average_us={:?}",
            chunk_scene_record.block_revision,
            chunk_scene_record.occupied_blocks,
            chunk_scene_record.vertex_count,
            chunk_scene_frame.frame_count(),
            chunk_scene_frame.average_frame_micros(),
        );
        lifecycle_stage = b"player-snapshot";
        let player_snapshot = player.snapshot().map_err(player_error)?;
        psp::dprintln!(
            "B03_PLAYER_PASS ticks={} position=({:.5},{:.5},{:.5}) yaw_units={} pitch_units={} render_origin=({},{},{}) controller_mapping=owner_psp_layout",
            player_snapshot.tick_index,
            player_snapshot.position.x,
            player_snapshot.position.y,
            player_snapshot.position.z,
            player_snapshot.yaw_units,
            player_snapshot.pitch_units,
            player_snapshot.render_origin.x,
            player_snapshot.render_origin.y,
            player_snapshot.render_origin.z,
        );
        renderer.release_mesh(world_mesh)?;
        renderer.release_mesh(chunk_scene_mesh)?;
        renderer.release_mesh(cube)?;
        renderer.release_mesh(triangle)?;
        renderer.release_texture(texture)?;
        lifecycle_stage = b"cleanup";
        Ok(())
    })();

    if lifecycle_result.is_err() {
        let _ = storage.seek(file, 0, SeekFrom::End);
        let _ = write_all(&mut storage, file, b"A04_FAIL_STAGE:");
        let _ = write_all(&mut storage, file, lifecycle_stage);
        let _ = write_all(&mut storage, file, b":tick=");
        let _ = write_all(&mut storage, file, &tick_clock.tick_index().to_le_bytes());
        let _ = storage.flush(file);
    }

    let completion_result = lifecycle_result.and_then(|()| {
        storage.seek(file, 0, SeekFrom::End)?;
        let layout = renderer.framebuffer_layout();
        let mut render_record = [0_u8; 64];
        render_record[..8].copy_from_slice(b"A04MET1\0");
        render_record[8..16].copy_from_slice(&frame_metrics.frame_count().to_le_bytes());
        render_record[16..24].copy_from_slice(&frame_metrics.total_frame_micros().to_le_bytes());
        render_record[24..32].copy_from_slice(&frame_metrics.worst_frame_micros().to_le_bytes());
        render_record[32..40].copy_from_slice(
            &frame_metrics
                .average_frame_micros()
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        render_record[40..44].copy_from_slice(&layout.front_color_offset().to_le_bytes());
        render_record[44..48].copy_from_slice(&layout.back_color_offset().to_le_bytes());
        render_record[48..52].copy_from_slice(&layout.depth_offset().to_le_bytes());
        render_record[52..56].copy_from_slice(&layout.total_bytes().to_le_bytes());
        render_record[56..60].copy_from_slice(&layout.remaining_bytes().to_le_bytes());
        write_all(&mut storage, file, &render_record)?;
        let mut core_record = [0_u8; 32];
        core_record[..8].copy_from_slice(CORE_RECORD_MAGIC);
        core_record[8..16].copy_from_slice(&tick_clock.tick_index().to_le_bytes());
        core_record[16..20].copy_from_slice(&core_actions_processed.to_le_bytes());
        core_record[20..28].copy_from_slice(&tick_clock.backlog_micros().to_le_bytes());
        core_record[28..32].copy_from_slice(&(TICK_DURATION_MICROS as u32).to_le_bytes());
        write_all(&mut storage, file, &core_record)?;
        write_all(&mut storage, file, &b03_record.encode())?;
        write_all(&mut storage, file, &chunk_scene_record.encode())?;
        write_all(
            &mut storage,
            file,
            &player.snapshot().map_err(player_error)?.encode(),
        )?;
        write_all(&mut storage, file, &d01_record.encode())?;
        write_all(&mut storage, file, B03_PASS_MARKER)?;
        write_all(&mut storage, file, B03_CHUNK_SCENE_PASS_MARKER)?;
        write_all(&mut storage, file, B03_COLLISION_PASS_MARKER)?;
        write_all(&mut storage, file, B03_VERTICAL_PASS_MARKER)?;
        write_all(&mut storage, file, B03_WALK_PASS_MARKER)?;
        write_all(&mut storage, file, B03_INTERACTION_PASS_MARKER)?;
        write_all(&mut storage, file, B03_PLAYER_INPUT_PASS_MARKER)?;
        write_all(&mut storage, file, B03_WORLD_LOOP_PASS_MARKER)?;
        write_all(&mut storage, file, B03_PLAYER_PASS_MARKER)?;
        write_all(&mut storage, file, D01_PASS_MARKER)?;
        write_all(&mut storage, file, PASS_MARKER)
    });
    let flush_result = storage.flush(file);
    let close_result = storage.close(file);
    completion_result?;
    flush_result?;
    close_result?;
    Ok(())
}

fn prepare_d01_record() -> PlatformResult<D01Record> {
    let random_digest = d01_random_replay_digest();
    let semantics_digest = d01_semantics_replay_digest();
    if random_digest != D01_RANDOM_EXPECTED || semantics_digest != D01_SEMANTICS_EXPECTED {
        psp::dprintln!(
            "D01_REPLAY_FAIL random={:016x} semantics={:016x}",
            random_digest,
            semantics_digest
        );
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "D01_REPLAY_PASS random={:016x} semantics={:016x} seeds=6 branches=72 samples=64",
        random_digest,
        semantics_digest
    );
    Ok(D01Record {
        random_digest,
        semantics_digest,
    })
}

fn core_clock_error(error: TickClockError) -> PlatformError {
    let kind = match error {
        TickClockError::TimeRegression => ErrorKind::ClockRegression,
        TickClockError::AccumulatorOverflow | TickClockError::TickOverflow => ErrorKind::Overflow,
    };
    PlatformError::new(Operation::Clock, kind, 0)
}

fn player_input_from_state(state: InputState) -> PlayerInput {
    let forward = normalize_analog_axis(state.analog_y, true);
    let strafe = -normalize_analog_axis(state.analog_x, false);
    let yaw_delta = (i16::from(state.held.contains(Buttons::L_TRIGGER))
        - i16::from(state.held.contains(Buttons::R_TRIGGER)))
        * 128;
    let pitch_delta = (i16::from(state.held.contains(Buttons::DOWN))
        - i16::from(state.held.contains(Buttons::UP)))
        * 128;
    PlayerInput::new(forward, strafe, yaw_delta, pitch_delta)
        .with_jump(state.held.contains(Buttons::TRIANGLE))
}

fn player_error(error: PlayerError) -> PlatformError {
    let kind = match error {
        PlayerError::PositionOverflow | PlayerError::TickIndexExhausted => ErrorKind::Overflow,
        PlayerError::NonFinitePosition
        | PlayerError::InvalidViewAngles
        | PlayerError::RenderOriginOutOfRange => ErrorKind::InvalidValue,
    };
    PlatformError::new(Operation::Input, kind, 0)
}

fn core_action_error(error: ActionStreamError) -> PlatformError {
    let kind = match error {
        ActionStreamError::Full => ErrorKind::BudgetExceeded,
        ActionStreamError::TickOverflow => ErrorKind::Overflow,
        ActionStreamError::InvalidTick
        | ActionStreamError::TickOrder
        | ActionStreamError::SequenceExhausted => ErrorKind::InvalidValue,
    };
    PlatformError::new(Operation::Input, kind, 0)
}

fn b03_ray_error(_error: RayError) -> PlatformError {
    PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0)
}

fn b03_world_error(error: rustcraft_core::debug_world::DebugWorldError) -> PlatformError {
    let kind = match error {
        rustcraft_core::debug_world::DebugWorldError::ArithmeticOverflow
        | rustcraft_core::debug_world::DebugWorldError::RevisionOverflow => ErrorKind::Overflow,
        rustcraft_core::debug_world::DebugWorldError::Unloaded
        | rustcraft_core::debug_world::DebugWorldError::OutOfBounds
        | rustcraft_core::debug_world::DebugWorldError::StaleSelection
        | rustcraft_core::debug_world::DebugWorldError::MissingFace
        | rustcraft_core::debug_world::DebugWorldError::Occupied
        | rustcraft_core::debug_world::DebugWorldError::AirPlacement => ErrorKind::InvalidValue,
    };
    PlatformError::new(Operation::Input, kind, 0)
}

fn b03_mesh_error(error: MeshBuildError) -> PlatformError {
    let kind = match error {
        MeshBuildError::VertexBudgetTooLarge
        | MeshBuildError::VertexBudgetExceeded
        | MeshBuildError::AllocationFailed => ErrorKind::BudgetExceeded,
        MeshBuildError::ArithmeticOverflow => ErrorKind::Overflow,
    };
    PlatformError::new(Operation::Render, kind, 0)
}

#[derive(Clone, Copy)]
struct B03Record {
    revision: u64,
    initial_vertices: u32,
    placed_vertices: u32,
    vertex_count: u32,
    selected: BlockPos,
    placed: BlockPos,
    broken: BlockPos,
}

impl B03Record {
    fn encode(self) -> [u8; 64] {
        let mut bytes = [0_u8; 64];
        bytes[..8].copy_from_slice(B03_RECORD_MAGIC);
        bytes[8..16].copy_from_slice(&self.revision.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.initial_vertices.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.placed_vertices.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.vertex_count.to_le_bytes());
        for (offset, position) in [(28, self.selected), (40, self.placed), (52, self.broken)] {
            bytes[offset..offset + 4].copy_from_slice(&position.x.to_le_bytes());
            bytes[offset + 4..offset + 8].copy_from_slice(&position.y.to_le_bytes());
            bytes[offset + 8..offset + 12].copy_from_slice(&position.z.to_le_bytes());
        }
        bytes
    }
}

struct D01Record {
    random_digest: u64,
    semantics_digest: u64,
}

impl D01Record {
    fn encode(&self) -> [u8; 40] {
        let mut bytes = [0_u8; 40];
        bytes[..8].copy_from_slice(b"D01MET1\0");
        bytes[8..16].copy_from_slice(&self.random_digest.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.semantics_digest.to_le_bytes());
        bytes[24..28].copy_from_slice(&6_u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&72_u32.to_le_bytes());
        bytes[32..36].copy_from_slice(&64_u32.to_le_bytes());
        bytes[36..40].copy_from_slice(&1_u32.to_le_bytes());
        bytes
    }
}

fn prepare_b03_mesh(
    renderer: &mut PspRenderer<4, B03_VERTEX_BUDGET, 1, 1024>,
) -> PlatformResult<(rustcraft_platform_api::MeshHandle, B03Record)> {
    let mut world = SyntheticFlatWorld::new();
    let selected = BlockPos::new(0, 1, 0);
    world
        .set_block(selected, SYNTHETIC_STONE)
        .map_err(b03_world_error)?;

    let original_mesh = WorldMesh::build(&world, B03_VERTEX_BUDGET).map_err(b03_mesh_error)?;
    let initial_vertices = original_mesh.vertices().len();
    let view_ray =
        Ray::new(DVec3::new(0.5, 1.5, 2.0), DVec3::new(0.0, 0.0, -1.0)).map_err(b03_ray_error)?;
    let hit = select_block(&world, view_ray, 8.0)
        .map_err(b03_ray_error)?
        .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0))?;
    if hit.block != selected {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let placed = place_adjacent(&mut world, hit, SYNTHETIC_STONE).map_err(b03_world_error)?;
    let after_place = WorldMesh::build(&world, B03_VERTEX_BUDGET).map_err(b03_mesh_error)?;
    let placed_vertices = after_place.vertices().len();
    drop(after_place);

    let placed_hit = select_block(&world, view_ray, 8.0)
        .map_err(b03_ray_error)?
        .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0))?;
    if placed_hit.block != placed || !original_mesh.is_stale(&world) {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    break_block(&mut world, placed_hit).map_err(b03_world_error)?;
    let broken = placed_hit.block;
    let final_mesh = WorldMesh::build(&world, B03_VERTEX_BUDGET).map_err(b03_mesh_error)?;
    if final_mesh.is_stale(&world) {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let view = final_mesh.draw_command().mesh;
    if view.vertices.len() > B03_VERTEX_BUDGET {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::BudgetExceeded,
            0,
        ));
    }
    let mut vertices = [RenderVertex::default(); B03_VERTEX_BUDGET];
    for (destination, source) in vertices.iter_mut().zip(view.vertices) {
        *destination = RenderVertex::new(source.uv, source.color, source.position);
    }
    let mesh = renderer.upload_mesh(MeshData::new(
        &vertices[..view.vertices.len()],
        None,
        RenderPass::Opaque,
    )?)?;
    let count = u32::try_from(view.vertices.len())
        .map_err(|_| PlatformError::new(Operation::Render, ErrorKind::Overflow, 0))?;
    let record = B03Record {
        revision: world.revision(),
        initial_vertices: u32::try_from(initial_vertices)
            .map_err(|_| PlatformError::new(Operation::Render, ErrorKind::Overflow, 0))?,
        placed_vertices: u32::try_from(placed_vertices)
            .map_err(|_| PlatformError::new(Operation::Render, ErrorKind::Overflow, 0))?,
        vertex_count: count,
        selected,
        placed,
        broken,
    };
    Ok((mesh, record))
}

fn upload_chunk_scene(
    renderer: &mut PspRenderer<4, B03_VERTEX_BUDGET, 1, 1024>,
    scene: &ChunkBackedDebugScene,
) -> PlatformResult<rustcraft_platform_api::MeshHandle> {
    let view = scene.mesh().draw_command().mesh;
    if view.vertices.len() > B03_VERTEX_BUDGET {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::BudgetExceeded,
            0,
        ));
    }
    let mut vertices = [RenderVertex::default(); B03_VERTEX_BUDGET];
    for (destination, source) in vertices.iter_mut().zip(view.vertices) {
        *destination = RenderVertex::new(source.uv, source.color, source.position);
    }
    renderer.upload_mesh(MeshData::new(
        &vertices[..view.vertices.len()],
        None,
        RenderPass::Opaque,
    )?)
}

fn verify_chunk_collision_path(
    scene: &ChunkBackedDebugScene,
    shape_buffer: &mut [Aabb],
) -> PlatformResult<()> {
    let mut probe =
        PlayerController::new(DVec3::new(7.5, 2.6200000047683716, 4.5)).map_err(player_error)?;
    let input = PlayerInput::new(127, 0, 0, 0);
    let mut hit_wall = false;
    for _ in 0..30 {
        let query = probe.swept_collision_bounds(input).map_err(player_error)?;
        let shape_count = scene
            .collision_shapes_in(query, shape_buffer)
            .map_err(collision_query_error)?;
        let motion = probe
            .tick_with_collisions(input, &shape_buffer[..shape_count])
            .map_err(player_error)?;
        hit_wall |= motion.collided_z;
    }
    if !hit_wall || (probe.position().z - 6.7).abs() > 1.0e-6 {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "B03_COLLISION_PASS ticks={} z={:.6} raised_block=(7,1,7) hit_wall={}",
        probe.tick_index(),
        probe.position().z,
        hit_wall
    );
    Ok(())
}

fn verify_chunk_vertical_path(
    scene: &ChunkBackedDebugScene,
    shape_buffer: &mut [Aabb],
) -> PlatformResult<()> {
    let mut probe = PlayerController::new_with_vertical_state(
        DVec3::new(6.5, 5.0 + 1.6200000047683716, 7.5),
        0.0,
        false,
    )
    .map_err(player_error)?;
    let mut first_ground_tick = 0;
    let mut last_motion = None;
    for tick in 1..=20 {
        let input = PlayerInput::default();
        let query = probe
            .swept_movement_collision_bounds(input)
            .map_err(player_error)?;
        let shape_count = scene
            .collision_shapes_in(query, shape_buffer)
            .map_err(collision_query_error)?;
        let motion = probe
            .tick_with_movement_physics(input, &shape_buffer[..shape_count])
            .map_err(player_error)?;
        if first_ground_tick == 0 && motion.on_ground {
            first_ground_tick = tick;
        }
        last_motion = Some(motion);
    }
    let motion = last_motion.ok_or(PlatformError::new(
        Operation::Input,
        ErrorKind::InvalidValue,
        0,
    ))?;
    if first_ground_tick != 11
        || !probe.on_ground()
        || !motion.collided_y
        || (probe.position().y - 2.6200000047683716).abs() > 1.0e-6
    {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "B03_VERTICAL_PASS ticks={} landing_tick={} y={:.9} vy={:.9} on_ground={}",
        probe.tick_index(),
        first_ground_tick,
        probe.position().y,
        probe.velocity().y,
        probe.on_ground()
    );
    Ok(())
}

fn verify_chunk_walk_path(
    scene: &ChunkBackedDebugScene,
    shape_buffer: &mut [Aabb],
) -> PlatformResult<()> {
    let mut probe = PlayerController::new_with_state(
        DVec3::new(6.5, 2.6200000047683716, 6.5),
        DVec3::new(0.0, 0.0, 0.0),
        true,
    )
    .map_err(player_error)?;
    let input = PlayerInput::new(127, 0, 0, 0);
    let mut last_motion = None;
    for _ in 0..5 {
        let query = probe
            .swept_movement_collision_bounds(input)
            .map_err(player_error)?;
        let shape_count = scene
            .collision_shapes_in(query, shape_buffer)
            .map_err(collision_query_error)?;
        let motion = probe
            .tick_with_movement_physics(input, &shape_buffer[..shape_count])
            .map_err(player_error)?;
        if motion.collided_x || motion.collided_z {
            return Err(PlatformError::new(
                Operation::Input,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        last_motion = Some(motion);
    }
    let motion = last_motion.ok_or(PlatformError::new(
        Operation::Input,
        ErrorKind::InvalidValue,
        0,
    ))?;
    if probe.tick_index() != 5
        || !probe.on_ground()
        || !motion.collided_y
        || (probe.position().z - 7.224025213830457).abs() > 1.0e-6
        || (probe.velocity().z - 0.10950386865395455).abs() > 1.0e-6
    {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "B03_WALK_PASS ticks={} z={:.9} vz={:.9} on_ground={}",
        probe.tick_index(),
        probe.position().z,
        probe.velocity().z,
        probe.on_ground()
    );
    Ok(())
}

fn verify_chunk_interaction_path(scene: &mut ChunkBackedDebugScene) -> PlatformResult<()> {
    let ray =
        Ray::new(DVec3::new(7.5, 1.5, 4.0), DVec3::new(0.0, 0.0, 1.0)).map_err(b03_ray_error)?;
    let first = scene
        .select_block(ray, 5.0)
        .map_err(chunk_scene_error)?
        .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0))?;
    if first.block != BlockPos::new(7, 1, 7) || first.face != rustcraft_core::math::RayFace::North {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let (placed, stale_after_place) = scene
        .place_selected(first, SYNTHETIC_STONE)
        .map_err(chunk_scene_error)?;
    if placed != BlockPos::new(7, 1, 6)
        || !stale_after_place
        || !scene.refresh_mesh_if_stale().map_err(chunk_scene_error)?
    {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let placed_hit = scene
        .select_block(ray, 3.0)
        .map_err(chunk_scene_error)?
        .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0))?;
    if placed_hit.block != placed
        || !scene
            .break_selected(placed_hit)
            .map_err(chunk_scene_error)?
        || !scene.refresh_mesh_if_stale().map_err(chunk_scene_error)?
    {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let record = scene.record().map_err(chunk_scene_error)?;
    if record.occupied_blocks != 10 || record.mesh_stale {
        return Err(PlatformError::new(
            Operation::Render,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "B03_INTERACTION_PASS target=({},{},{}) placed=({},{},{}) broken=({},{},{}) mesh_refreshed=true",
        first.block.x,
        first.block.y,
        first.block.z,
        placed.x,
        placed.y,
        placed.z,
        placed_hit.block.x,
        placed_hit.block.y,
        placed_hit.block.z
    );
    Ok(())
}

fn verify_player_interaction_path(scene: &ChunkBackedDebugScene) -> PlatformResult<()> {
    let jump_input = player_input_from_state(InputState {
        held: Buttons::TRIANGLE,
        ..InputState::default()
    });
    if !jump_input.jump {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let mut player =
        PlayerController::new(DVec3::new(7.5, 2.6200000047683716, 4.5)).map_err(player_error)?;
    player
        .tick(PlayerInput::new(0, 0, 0, 20 * 256))
        .map_err(player_error)?;
    let target = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput::default(),
            SURVIVAL_BLOCK_REACH,
        )
        .map_err(chunk_scene_error)?;
    let hit = target
        .target
        .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0))?;
    if hit.block != BlockPos::new(7, 1, 7)
        || hit.face != rustcraft_core::math::RayFace::North
        || target.action != PlayerInteractionAction::None
    {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    let attack = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput {
                attack_pressed: true,
                use_pressed: false,
            },
            SURVIVAL_BLOCK_REACH,
        )
        .map_err(chunk_scene_error)?;
    let use_block = scene
        .player_interaction_tick(
            &player,
            PlayerInteractionInput {
                attack_pressed: false,
                use_pressed: true,
            },
            SURVIVAL_BLOCK_REACH,
        )
        .map_err(chunk_scene_error)?;
    if attack.target != Some(hit)
        || attack.action != PlayerInteractionAction::Attack(hit)
        || use_block.target != Some(hit)
        || use_block.action != PlayerInteractionAction::Use(hit)
    {
        return Err(PlatformError::new(
            Operation::Input,
            ErrorKind::InvalidValue,
            0,
        ));
    }
    psp::dprintln!(
        "B03_PLAYER_INPUT_PASS eye=({:.2},{:.2},{:.2}) target=({},{},{}) face={:?} survival_reach={:.1} jump_triangle=true attack_circle=true use_cross=true edits=delegated",
        player.position().x,
        player.position().y,
        player.position().z,
        hit.block.x,
        hit.block.y,
        hit.block.z,
        hit.face,
        SURVIVAL_BLOCK_REACH,
    );
    Ok(())
}

fn collision_query_error(error: rustcraft_core::debug_world::CollisionQueryError) -> PlatformError {
    match error {
        rustcraft_core::debug_world::CollisionQueryError::OutputCapacityExceeded
        | rustcraft_core::debug_world::CollisionQueryError::QueryTooLarge => {
            PlatformError::new(Operation::Memory, ErrorKind::BudgetExceeded, 0)
        }
        _ => PlatformError::new(Operation::Input, ErrorKind::InvalidValue, 0),
    }
}

fn chunk_scene_error(
    error: rustcraft_core::debug_world::ChunkBackedDebugSceneError,
) -> PlatformError {
    let (operation, kind) = match error {
        rustcraft_core::debug_world::ChunkBackedDebugSceneError::Chunk(
            rustcraft_core::chunks::ChunkError::AllocationFailed,
        )
        | rustcraft_core::debug_world::ChunkBackedDebugSceneError::Mesh(
            rustcraft_core::chunk_mesh::ChunkMeshError::AllocationFailed,
        ) => (Operation::Memory, ErrorKind::BudgetExceeded),
        rustcraft_core::debug_world::ChunkBackedDebugSceneError::Mesh(
            rustcraft_core::chunk_mesh::ChunkMeshError::VertexBudgetExceeded,
        ) => (Operation::Render, ErrorKind::BudgetExceeded),
        rustcraft_core::debug_world::ChunkBackedDebugSceneError::Interaction(_) => {
            (Operation::Input, ErrorKind::InvalidValue)
        }
        _ => (Operation::Render, ErrorKind::InvalidValue),
    };
    PlatformError::new(operation, kind, 0)
}

fn drain_core_actions(stream: &mut ActionStream<2>, progress: TickProgress) -> u32 {
    let mut count = 0;
    if let Some(first_tick) = progress.first_tick {
        for offset in 0..progress.executed_ticks {
            let tick = first_tick + u64::from(offset);
            while let Some(event) = stream.pop_due(tick) {
                psp::dprintln!(
                    "B01_ACTION sequence={} tick={} action={:?}",
                    event.sequence,
                    event.tick,
                    event.action
                );
                count += 1;
            }
        }
    }
    count
}

fn enqueue_player_interaction_edges<const CAPACITY: usize>(
    stream: &mut ActionStream<CAPACITY>,
    state: InputState,
    current_tick: u64,
) -> PlatformResult<u32> {
    let mut queued = 0_u32;
    for (device_button, semantic_button) in [
        (Buttons::CROSS, SemanticButton::Use),
        (Buttons::CIRCLE, SemanticButton::Attack),
    ] {
        if state.pressed.contains(device_button) {
            stream
                .enqueue_next_tick(
                    current_tick,
                    InputAction::SetButton {
                        button: semantic_button,
                        pressed: true,
                    },
                )
                .map_err(core_action_error)?;
            queued = queued
                .checked_add(1)
                .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::Overflow, 0))?;
        }
    }
    Ok(queued)
}

fn drain_player_interaction_actions(
    stream: &mut ActionStream<64>,
    tick: u64,
    scene: &ChunkBackedDebugScene,
    player: &PlayerController,
) -> PlatformResult<u32> {
    let mut processed = 0_u32;
    while let Some(event) = stream.pop_due(tick) {
        let interaction_input = match event.action {
            InputAction::SetButton {
                button: SemanticButton::Attack,
                pressed: true,
            } => PlayerInteractionInput {
                attack_pressed: true,
                use_pressed: false,
            },
            InputAction::SetButton {
                button: SemanticButton::Use,
                pressed: true,
            } => PlayerInteractionInput {
                attack_pressed: false,
                use_pressed: true,
            },
            _ => continue,
        };
        match scene.player_interaction_tick(player, interaction_input, SURVIVAL_BLOCK_REACH) {
            Ok(result) => psp::dprintln!(
                "B03_LIVE_INPUT sequence={} tick={} intent={:?} target={:?}",
                event.sequence,
                event.tick,
                result.action,
                result.target.map(|hit| (hit.block, hit.face)),
            ),
            Err(error) => psp::dprintln!(
                "B03_LIVE_INPUT_REJECTED sequence={} tick={} error={:?}",
                event.sequence,
                event.tick,
                error,
            ),
        }
        processed = processed
            .checked_add(1)
            .ok_or_else(|| PlatformError::new(Operation::Input, ErrorKind::Overflow, 0))?;
    }
    Ok(processed)
}

fn remove_if_present(storage: &mut PspStorage, path: &str) -> PlatformResult<()> {
    if let Ok(file) = storage.open(path, OpenOptions::READ) {
        storage.close(file)?;
        storage.remove_file(path)?;
    }
    Ok(())
}

#[repr(align(16))]
struct AlignedPixels([u8; 16 * 16 * 4]);

fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> u32 {
    u32::from(red) | (u32::from(green) << 8) | (u32::from(blue) << 16) | (u32::from(alpha) << 24)
}

fn triangle_vertices() -> [RenderVertex; 3] {
    [
        RenderVertex::new([0.0, 0.0], rgba(255, 48, 48, 255), [-1.55, -0.65, -3.0]),
        RenderVertex::new([0.0, 0.0], rgba(48, 80, 255, 255), [-0.45, -0.65, -3.0]),
        RenderVertex::new([0.0, 0.0], rgba(48, 255, 48, 255), [-1.00, 0.65, -3.0]),
    ]
}

fn cube_vertices() -> [RenderVertex; 36] {
    let half = 0.55;
    let corners = [
        [-half, -half, half],
        [-half, half, half],
        [half, half, half],
        [half, -half, half],
        [-half, -half, -half],
        [-half, half, -half],
        [half, half, -half],
        [half, -half, -half],
    ];
    let faces = [
        [0, 3, 2, 1], // front, normal toward the camera
        [4, 5, 6, 7], // back
        [4, 0, 1, 5], // left
        [3, 7, 6, 2], // right
        [1, 2, 6, 5], // top
        [0, 4, 7, 3], // bottom
    ];
    let face_uv = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    // PSP GU now follows the platform-neutral outward/CCW mesh convention.
    let triangle_corners = [0, 2, 1, 0, 3, 2];
    let mut vertices = [RenderVertex::default(); 36];
    let mut output = 0;
    for face in faces {
        for index in triangle_corners {
            let corner = face[index];
            vertices[output] =
                RenderVertex::new(face_uv[index], rgba(255, 255, 255, 255), corners[corner]);
            output += 1;
        }
    }
    vertices
}

fn cube_model() -> Matrix4 {
    // R_y(30°) * R_x(20°), followed by a translation to z=-3.
    Matrix4([
        0.866_025_4,
        0.0,
        -0.5,
        0.0,
        0.171_010_08,
        0.939_692_6,
        0.296_198_13,
        0.0,
        0.469_846_3,
        -0.342_020_15,
        0.813_797_65,
        0.0,
        0.68,
        0.0,
        -3.0,
        1.0,
    ])
}
