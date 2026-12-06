use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{
    BlockQuery, ChunkHandle, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
};
use rustcraft_core::lightmap::{LightmapInputs, build_legacy_lightmap};
use rustcraft_core::streaming::{
    ChunkWindow, MeshReplacementError, MeshReplacementStage, StreamingStep, StreamingTransition,
};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;

const RESIDENT_CHUNKS: usize = 12;
const MESH_VERTEX_BUDGET: usize = 8192;
const RUNTIME_MESH_CAPACITY: usize = 48;

#[test]
fn seed_three_radius_two_lightmapped_meshes_fit_runtime_capacity() {
    const WINDOW_RADIUS: i32 = 2;
    const WINDOW_CHUNKS: usize = 25;
    const RESIDENT_CAPACITY: usize = WINDOW_CHUNKS + 5;
    const MESH_CAPACITY: usize = WINDOW_CHUNKS * 16 * 3;

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        RESIDENT_CAPACITY,
        RESIDENT_CAPACITY * 16,
        RESIDENT_CAPACITY * 16 * MESH_VERTEX_BUDGET,
        RESIDENT_CAPACITY,
    ))
    .unwrap();
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut handles = Vec::with_capacity(WINDOW_CHUNKS);

    for z in -WINDOW_RADIUS..=WINDOW_RADIUS {
        for x in -WINDOW_RADIUS..=WINDOW_RADIUS {
            let position = ChunkPos::new(x, z);
            let handle = chunks.request_chunk(position).unwrap();
            generator
                .populate_chunk_store(&mut chunks, handle, position)
                .unwrap();
            for state in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                chunks.advance_lifecycle(handle, state).unwrap();
            }
            handles.push(handle);
        }
    }

    let spawn = find_safe_spawn(&chunks, 0, 0).expect("seed three has a safe spawn near origin");
    assert_eq!(spawn.x.fract(), 0.5);
    assert_eq!(spawn.z.fract(), 0.5);

    let mut mesh_count = 0;
    let mut vertex_count = 0;
    let mut section_count = 0;
    let window = ChunkWindow::new(WINDOW_RADIUS as u8).unwrap();
    let lightmap = build_legacy_lightmap(&LightmapInputs::overworld_for_time(0, 0.0));
    for &handle in &handles {
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .unwrap()
                .is_none()
            {
                continue;
            }
            section_count += 1;
            let mesh = ChunkMesh::build_in_window_with_lightmap(
                &chunks,
                handle,
                section_y,
                MESH_VERTEX_BUDGET,
                window,
                ChunkPos::new(0, 0),
                &lightmap,
            )
            .unwrap();
            for vertices in [
                mesh.vertices(),
                mesh.cutout_vertices(),
                mesh.translucent_vertices(),
            ] {
                assert!(vertices.len() <= MESH_VERTEX_BUDGET);
                if !vertices.is_empty() {
                    mesh_count += 1;
                    vertex_count += vertices.len();
                }
            }
        }
    }

    assert_eq!(handles.len(), WINDOW_CHUNKS);
    assert!(section_count > 0);
    assert!(
        mesh_count <= MESH_CAPACITY,
        "{mesh_count} meshes exceed expanded runtime capacity {MESH_CAPACITY}"
    );
    assert!(handles.iter().all(|&handle| {
        chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready) && !chunks.is_dirty(handle).unwrap()
    }));
    println!(
        "seed=3 radius=2 chunks={} sections={section_count} meshes={mesh_count} vertices={vertex_count} spawn={:?}",
        handles.len(),
        spawn
    );
}

#[test]
fn seed_three_radius_one_world_fits_runtime_and_has_safe_spawn() {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        RESIDENT_CHUNKS,
        RESIDENT_CHUNKS * 16,
        RESIDENT_CHUNKS * 16 * MESH_VERTEX_BUDGET,
        RESIDENT_CHUNKS,
    ))
    .unwrap();
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut handles = Vec::with_capacity(9);

    for z in -1..=1 {
        for x in -1..=1 {
            let position = ChunkPos::new(x, z);
            let handle = chunks.request_chunk(position).unwrap();
            generator
                .populate_chunk_store(&mut chunks, handle, position)
                .unwrap();
            for state in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                chunks.advance_lifecycle(handle, state).unwrap();
            }
            handles.push(handle);
        }
    }

    let spawn = find_safe_spawn(&chunks, 0, 0).expect("seed three has a safe spawn near origin");
    assert_eq!(spawn.x.fract(), 0.5);
    assert_eq!(spawn.z.fract(), 0.5);

    let mut mesh_count = 0;
    let mut section_count = 0;
    for &handle in &handles {
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .unwrap()
                .is_none()
            {
                continue;
            }
            section_count += 1;
            let mesh = ChunkMesh::build(&chunks, handle, section_y, MESH_VERTEX_BUDGET).unwrap();
            for vertices in [mesh.vertices(), mesh.cutout_vertices()] {
                if !vertices.is_empty() {
                    assert!(vertices.len() <= MESH_VERTEX_BUDGET);
                    mesh_count += 1;
                }
            }
        }
    }

    assert!(section_count > 0);
    assert!(
        mesh_count <= RUNTIME_MESH_CAPACITY,
        "{mesh_count} meshes exceed PSP runtime capacity"
    );
    println!(
        "seed=3 chunks={} sections={section_count} meshes={mesh_count} spawn={:?}",
        handles.len(),
        spawn
    );
    assert!(handles.iter().all(|&handle| {
        chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready) && !chunks.is_dirty(handle).unwrap()
    }));

    let window = ChunkWindow::new(1).unwrap();
    let start_center = ChunkPos::new(0, 0);
    let target_center = ChunkPos::new(1, 0);
    let mut streaming = StreamingTransition::new(start_center);
    streaming.begin(target_center);
    let mut resident_positions = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
    for (output, &handle) in resident_positions.iter_mut().zip(&handles) {
        *output = chunks.position(handle).unwrap();
    }
    let mut loads = [ChunkPos::new(0, 0); 3];
    let mut evictions = [ChunkPos::new(0, 0); 3];
    let mut step = streaming
        .plan_step(
            window,
            &resident_positions[..handles.len()],
            &mut loads,
            &mut evictions,
            0,
        )
        .unwrap();
    assert!(matches!(
        step,
        rustcraft_core::streaming::StreamingStep::LoadChunk {
            center,
            evict_count: 3,
            ..
        } if center == target_center
    ));
    assert_eq!(streaming.committed_center(), start_center);
    assert_eq!(streaming.target_center(), Some(target_center));

    let mut loaded_count = 0;
    let commit_evict_count = loop {
        match step {
            rustcraft_core::streaming::StreamingStep::LoadChunk {
                center,
                position,
                evict_count,
            } => {
                assert_eq!(center, target_center);
                assert_eq!(evict_count, 3);
                let handle = chunks.request_chunk(position).unwrap();
                generator
                    .populate_chunk_store(&mut chunks, handle, position)
                    .unwrap();
                for state in [
                    ChunkLifecycle::Lighting,
                    ChunkLifecycle::MeshPending,
                    ChunkLifecycle::Ready,
                ] {
                    chunks.advance_lifecycle(handle, state).unwrap();
                }
                handles.push(handle);
                loaded_count += 1;
                assert!(loaded_count <= 3);

                for output in &mut resident_positions {
                    *output = ChunkPos::new(0, 0);
                }
                for (output, &resident_handle) in resident_positions.iter_mut().zip(&handles) {
                    *output = chunks.position(resident_handle).unwrap();
                }
                step = streaming
                    .plan_step(
                        window,
                        &resident_positions[..handles.len()],
                        &mut loads,
                        &mut evictions,
                        0,
                    )
                    .unwrap();
            }
            rustcraft_core::streaming::StreamingStep::ReadyToCommit {
                center,
                evict_count,
            } => {
                assert_eq!(center, target_center);
                assert_eq!(loaded_count, 3);
                break evict_count;
            }
            other => panic!("unexpected transition step: {other:?}"),
        }
    };
    assert_eq!(commit_evict_count, 3);

    assert_eq!(
        streaming.preflight_meshes(target_center, || {
            let mesh_count = mesh_count_for_window(&chunks, &handles, window, target_center);
            if mesh_count <= RUNTIME_MESH_CAPACITY {
                Ok(())
            } else {
                Err(mesh_count)
            }
        }),
        Ok(true)
    );

    let mut committed_handles = Vec::with_capacity(9);
    for handle in handles {
        let position = chunks.position(handle).unwrap();
        if evictions[..commit_evict_count].contains(&position) {
            chunks.evict_clean(handle).unwrap();
        } else {
            committed_handles.push(handle);
        }
    }
    assert_eq!(committed_handles.len(), 9);
    assert!(committed_handles.iter().all(|&handle| {
        window.contains(target_center, chunks.position(handle).unwrap())
            && chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
    }));

    let committed_mesh_count =
        mesh_count_for_window(&chunks, &committed_handles, window, target_center);
    assert!(committed_mesh_count <= RUNTIME_MESH_CAPACITY);
    assert!(streaming.commit(target_center));
    assert_eq!(streaming.committed_center(), target_center);
    assert_eq!(streaming.target_center(), None);
    println!("streamed_center=1,0 chunks=9 meshes={committed_mesh_count}");
}

#[test]
fn generated_boundary_load_save_and_mesh_failures_retry_without_losing_the_drawable_window() {
    const RETRY_TICKS: u64 = 20;

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        RESIDENT_CHUNKS,
        RESIDENT_CHUNKS * 16,
        RESIDENT_CHUNKS * 16 * MESH_VERTEX_BUDGET,
        RESIDENT_CHUNKS,
    ))
    .unwrap();
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let window = ChunkWindow::new(1).unwrap();
    let start_center = ChunkPos::new(0, 0);
    let target_center = ChunkPos::new(1, 0);
    let mut handles = Vec::with_capacity(RESIDENT_CHUNKS);

    for z in -1..=1 {
        for x in -1..=1 {
            handles.push(generate_ready_chunk(
                &mut chunks,
                &mut generator,
                ChunkPos::new(x, z),
            ));
        }
    }
    let old_meshes = mesh_keys_for_window(&chunks, &handles, window, start_center);
    assert!(!old_meshes.is_empty());
    assert!(old_meshes.len() <= RUNTIME_MESH_CAPACITY);
    let mut visible_meshes = old_meshes.clone();

    let mut transition = StreamingTransition::new(start_center);
    transition.begin(target_center);
    let mut resident_positions = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
    let mut loads = [ChunkPos::new(0, 0); 3];
    let mut evictions = [ChunkPos::new(0, 0); 3];
    let mut tick = 100;
    let mut injected_load_failure = false;
    let mut loaded_count = 0;
    let evict_count = loop {
        for (output, &handle) in resident_positions.iter_mut().zip(&handles) {
            *output = chunks.position(handle).unwrap();
        }
        let step = transition
            .plan_step(
                window,
                &resident_positions[..handles.len()],
                &mut loads,
                &mut evictions,
                tick,
            )
            .unwrap();
        match step {
            StreamingStep::LoadChunk {
                center,
                position,
                evict_count,
            } => {
                assert_eq!(center, target_center);
                assert_eq!(evict_count, 3);
                if !injected_load_failure {
                    injected_load_failure = true;
                    assert_eq!(
                        transition.execute_load(center, position, tick, || {
                            Err::<(), _>("injected generated-chunk read failure")
                        }),
                        Err("injected generated-chunk read failure")
                    );
                    assert_eq!(transition.committed_center(), start_center);
                    assert_eq!(chunks.resident_chunk_count(), 9);
                    assert_eq!(visible_meshes, old_meshes);
                    assert!(matches!(
                        transition
                            .plan_step(
                                window,
                                &resident_positions[..handles.len()],
                                &mut loads,
                                &mut evictions,
                                tick + RETRY_TICKS - 1,
                            )
                            .unwrap(),
                        StreamingStep::Waiting { center, .. } if center == target_center
                    ));
                    tick += RETRY_TICKS;
                    continue;
                }

                assert!(
                    transition
                        .execute_load(center, position, tick, || {
                            handles.push(generate_ready_chunk(
                                &mut chunks,
                                &mut generator,
                                position,
                            ));
                            Ok::<(), &'static str>(())
                        })
                        .unwrap()
                );
                loaded_count += 1;
                assert!(loaded_count <= 3);
            }
            StreamingStep::ReadyToCommit {
                center,
                evict_count,
            } => {
                assert_eq!(center, target_center);
                assert_eq!(loaded_count, 3);
                break evict_count;
            }
            other => panic!("unexpected generated-window transition: {other:?}"),
        }
    };
    assert_eq!(evict_count, 3);
    assert_eq!(chunks.resident_chunk_count(), RESIDENT_CHUNKS);

    let target_meshes = mesh_keys_for_window(&chunks, &handles, window, target_center);
    assert!(!target_meshes.is_empty());
    assert!(target_meshes.len() <= RUNTIME_MESH_CAPACITY);
    assert_ne!(
        target_meshes,
        unbounded_mesh_keys_for_window(&chunks, &handles, window, target_center),
        "the outgoing resident chunks must not occlude target-window boundary faces"
    );

    let dirty_position = evictions[0];
    let dirty_handle = *handles
        .iter()
        .find(|&&handle| chunks.position(handle).ok() == Some(dirty_position))
        .expect("first outgoing chunk is resident");
    chunks.mark_dirty(dirty_handle).unwrap();
    chunks
        .advance_lifecycle(dirty_handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(dirty_handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.finish_save_failure(dirty_handle).unwrap();
    assert_eq!(
        transition.finish_precommit(
            target_center,
            dirty_position,
            tick,
            Err("injected dirty outgoing-chunk save failure"),
        ),
        Err("injected dirty outgoing-chunk save failure")
    );
    assert_eq!(transition.committed_center(), start_center);
    assert_eq!(visible_meshes, old_meshes);
    assert_eq!(chunks.resident_chunk_count(), 12);
    assert!(chunks.is_dirty(dirty_handle).unwrap());
    assert!(chunks.evict_clean_many(&evictions[..evict_count]).is_err());
    assert_eq!(chunks.resident_chunk_count(), 12);
    for position in &evictions[..evict_count] {
        assert!(
            handles
                .iter()
                .any(|&handle| { chunks.position(handle).ok() == Some(*position) })
        );
    }
    assert!(matches!(
        transition
            .plan_step(
                window,
                &resident_positions[..handles.len()],
                &mut loads,
                &mut evictions,
                tick + RETRY_TICKS - 1,
            )
            .unwrap(),
        StreamingStep::Waiting { center, .. } if center == target_center
    ));

    tick += RETRY_TICKS;
    assert!(matches!(
        transition
            .plan_step(
                window,
                &resident_positions[..handles.len()],
                &mut loads,
                &mut evictions,
                tick,
            )
            .unwrap(),
        StreamingStep::ReadyToCommit { center, evict_count: 3 } if center == target_center
    ));
    chunks
        .advance_lifecycle(dirty_handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(dirty_handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.mark_saved_after_commit(dirty_handle).unwrap();
    assert!(!chunks.is_dirty(dirty_handle).unwrap());
    for position in &evictions[..evict_count] {
        assert!(
            transition
                .finish_precommit(target_center, *position, tick, Ok::<(), &'static str>(()))
                .unwrap()
        );
    }

    assert_eq!(
        transition.preflight_meshes(target_center, || Ok::<(), usize>(())),
        Ok(true)
    );

    let blocked_position = evictions[0];
    let failed_upload = transition.execute_mesh_commit(
        target_center,
        blocked_position,
        tick,
        |stage| match stage {
            MeshReplacementStage::Replace => {
                visible_meshes.clear();
                visible_meshes.extend(target_meshes.iter().take(1).copied());
                Err("injected target mesh upload failure")
            }
            MeshReplacementStage::Commit => panic!("failed upload must not evict chunks"),
            MeshReplacementStage::Restore => {
                visible_meshes.clear();
                visible_meshes.extend(old_meshes.iter().copied());
                Ok(())
            }
        },
    );
    assert_eq!(
        failed_upload,
        Err(MeshReplacementError::Replace(
            "injected target mesh upload failure"
        ))
    );
    assert_eq!(visible_meshes, old_meshes);
    assert_eq!(transition.committed_center(), start_center);
    assert_eq!(chunks.resident_chunk_count(), RESIDENT_CHUNKS);
    for position in &evictions[..evict_count] {
        assert!(
            handles
                .iter()
                .any(|&handle| chunks.position(handle).ok() == Some(*position))
        );
    }
    assert!(matches!(
        transition
            .plan_step(
                window,
                &resident_positions[..handles.len()],
                &mut loads,
                &mut evictions,
                tick + RETRY_TICKS - 1,
            )
            .unwrap(),
        StreamingStep::Waiting { center, .. } if center == target_center
    ));

    tick += RETRY_TICKS;
    let retry = transition
        .plan_step(
            window,
            &resident_positions[..handles.len()],
            &mut loads,
            &mut evictions,
            tick,
        )
        .unwrap();
    assert!(matches!(
        retry,
        StreamingStep::ReadyToCommit { center, evict_count: 3 } if center == target_center
    ));
    assert_eq!(
        transition.preflight_meshes(target_center, || Ok::<(), usize>(())),
        Ok(true)
    );

    assert!(
        transition
            .execute_mesh_commit(target_center, blocked_position, tick, |stage| match stage {
                MeshReplacementStage::Replace => {
                    visible_meshes.clear();
                    visible_meshes.extend(target_meshes.iter().copied());
                    Ok(())
                }
                MeshReplacementStage::Commit => chunks
                    .evict_clean_many(&evictions[..evict_count])
                    .map_err(|_| "atomic clean eviction failed"),
                MeshReplacementStage::Restore => {
                    visible_meshes.clear();
                    visible_meshes.extend(old_meshes.iter().copied());
                    Ok(())
                }
            })
            .unwrap()
    );
    assert_eq!(transition.committed_center(), target_center);
    assert_eq!(chunks.resident_chunk_count(), 9);

    handles.retain(|&handle| chunks.position(handle).is_ok());
    assert_eq!(handles.len(), 9);
    assert!(handles.iter().all(|&handle| {
        let position = chunks.position(handle).unwrap();
        window.contains(target_center, position)
            && chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
    }));
    assert_eq!(
        visible_meshes,
        mesh_keys_for_window(&chunks, &handles, window, target_center)
    );
}

#[test]
fn synthetic_window_streams_256_signed_chunk_crossings_with_bounded_residency_and_no_mesh_holes() {
    const SECTION_BYTES: usize = 8192;
    const CROSSINGS: i32 = 256;
    const FLOOR_BLOCKS_PER_CHUNK: usize = 16 * 16;

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        RESIDENT_CHUNKS,
        RESIDENT_CHUNKS,
        RESIDENT_CHUNKS * SECTION_BYTES,
        RESIDENT_CHUNKS,
    ))
    .unwrap();
    let window = ChunkWindow::new(1).unwrap();
    let start_center = ChunkPos::new(-129, 7);
    let mut center = start_center;
    let mut handles = Vec::with_capacity(RESIDENT_CHUNKS);

    for chunk_z in (center.z - 1)..=(center.z + 1) {
        for chunk_x in (center.x - 1)..=(center.x + 1) {
            handles.push(load_synthetic_floor_chunk(
                &mut chunks,
                ChunkPos::new(chunk_x, chunk_z),
            ));
        }
    }

    let mut transition = StreamingTransition::new(start_center);
    let mut resident_positions = [ChunkPos::new(0, 0); RESIDENT_CHUNKS];
    let mut loads = [ChunkPos::new(0, 0); 3];
    let mut evictions = [ChunkPos::new(0, 0); 3];
    let mut visible_mesh_center = start_center;
    let mut total_loaded = handles.len();
    let mut total_evicted = 0;
    let mut max_residents = chunks.resident_chunk_count();
    let mut max_sections = chunks.section_count();
    let mut max_section_bytes = chunks.section_bytes();

    for crossing in 1..=CROSSINGS {
        let target_center = ChunkPos::new(start_center.x + crossing, start_center.z);
        transition.begin(target_center);
        let mut loaded_this_crossing = 0;
        let evict_count = loop {
            for (output, &handle) in resident_positions.iter_mut().zip(&handles) {
                *output = chunks.position(handle).unwrap();
            }
            let step = transition
                .plan_step(
                    window,
                    &resident_positions[..handles.len()],
                    &mut loads,
                    &mut evictions,
                    crossing as u64,
                )
                .unwrap();

            match step {
                StreamingStep::LoadChunk {
                    center: planned_center,
                    position,
                    evict_count,
                } => {
                    assert_eq!(planned_center, target_center);
                    assert_eq!(evict_count, 3);
                    assert_eq!(transition.committed_center(), center);
                    assert_eq!(visible_mesh_center, center);
                    assert!(
                        transition
                            .execute_load(planned_center, position, crossing as u64, || {
                                handles.push(load_synthetic_floor_chunk(&mut chunks, position));
                                Ok::<(), &'static str>(())
                            })
                            .unwrap()
                    );
                    loaded_this_crossing += 1;
                    total_loaded += 1;
                    max_residents = max_residents.max(chunks.resident_chunk_count());
                    max_sections = max_sections.max(chunks.section_count());
                    max_section_bytes = max_section_bytes.max(chunks.section_bytes());
                    assert!(chunks.resident_chunk_count() <= RESIDENT_CHUNKS);
                    assert!(chunks.section_count() <= RESIDENT_CHUNKS);
                    assert!(chunks.section_bytes() <= RESIDENT_CHUNKS * SECTION_BYTES);
                }
                StreamingStep::ReadyToCommit {
                    center: planned_center,
                    evict_count,
                } => {
                    assert_eq!(planned_center, target_center);
                    assert_eq!(loaded_this_crossing, 3);
                    break evict_count;
                }
                other => panic!("unexpected 256-crossing stream step: {other:?}"),
            }
        };

        assert_eq!(evict_count, 3);
        assert_eq!(chunks.resident_chunk_count(), RESIDENT_CHUNKS);
        assert_eq!(transition.committed_center(), center);

        let mut visible_top_area = 0.0_f64;
        let mut target_chunk_count = 0;
        for chunk_z in (target_center.z - 1)..=(target_center.z + 1) {
            for chunk_x in (target_center.x - 1)..=(target_center.x + 1) {
                let position = ChunkPos::new(chunk_x, chunk_z);
                let handle = *handles
                    .iter()
                    .find(|&&handle| chunks.position(handle).ok() == Some(position))
                    .expect("every target-window chunk must be resident");
                assert_eq!(chunks.lifecycle(handle), Ok(ChunkLifecycle::Ready));
                target_chunk_count += 1;

                for local_z in 0..16 {
                    for local_x in 0..16 {
                        let block =
                            BlockPos::new(chunk_x * 16 + local_x, 0, chunk_z * 16 + local_z);
                        assert_eq!(
                            chunks.block(block),
                            BlockQuery::Loaded(BlockState::from_raw(1))
                        );
                    }
                }

                let mesh = ChunkMesh::build_in_window(
                    &chunks,
                    handle,
                    0,
                    MESH_VERTEX_BUDGET,
                    window,
                    target_center,
                )
                .unwrap();
                for triangle in mesh.vertices().chunks_exact(3) {
                    if triangle.iter().all(|vertex| vertex.position[1] == 1.0) {
                        let a = triangle[0].position;
                        let b = triangle[1].position;
                        let c = triangle[2].position;
                        let area = ((b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0]))
                            .abs()
                            * 0.5;
                        visible_top_area += f64::from(area);
                    }
                }
            }
        }
        assert_eq!(target_chunk_count, 9);
        let expected_top_area = (9 * FLOOR_BLOCKS_PER_CHUNK) as f64;
        assert!(
            (visible_top_area - expected_top_area).abs() < 0.01,
            "crossing {crossing}: target mesh top area {visible_top_area}, expected {expected_top_area}"
        );
        assert!(
            transition
                .preflight_meshes(target_center, || {
                    if (visible_top_area - expected_top_area).abs() < 0.01 {
                        Ok(())
                    } else {
                        Err("target window mesh has a hole")
                    }
                })
                .unwrap()
        );

        assert!(
            transition
                .execute_mesh_commit(target_center, evictions[0], crossing as u64, |stage| {
                    match stage {
                        MeshReplacementStage::Replace => Ok(()),
                        MeshReplacementStage::Commit => chunks
                            .evict_clean_many(&evictions[..evict_count])
                            .map_err(|_| "target window eviction failed"),
                        MeshReplacementStage::Restore => Ok(()),
                    }
                },)
                .unwrap()
        );
        total_evicted += evict_count;
        handles.retain(|&handle| chunks.position(handle).is_ok());
        assert_eq!(chunks.resident_chunk_count(), 9);
        assert_eq!(handles.len(), 9);
        assert_eq!(transition.committed_center(), target_center);
        assert_eq!(transition.target_center(), None);
        center = target_center;
        visible_mesh_center = target_center;
    }

    assert_eq!(center, ChunkPos::new(127, 7));
    assert_eq!(transition.committed_center(), center);
    assert_eq!(total_loaded, 9 + CROSSINGS as usize * 3);
    assert_eq!(total_evicted, CROSSINGS as usize * 3);
    assert_eq!(max_residents, RESIDENT_CHUNKS);
    assert_eq!(max_sections, RESIDENT_CHUNKS);
    assert_eq!(max_section_bytes, RESIDENT_CHUNKS * SECTION_BYTES);
    assert_eq!(chunks.resident_chunk_count(), 9);
    assert_eq!(chunks.section_count(), 9);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct MeshKey {
    chunk: ChunkPos,
    section_y: u8,
    cutout: bool,
}

fn load_synthetic_floor_chunk(chunks: &mut ChunkStore, position: ChunkPos) -> ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    for local_z in 0..16 {
        for local_x in 0..16 {
            chunks
                .load_block(
                    handle,
                    BlockPos::new(position.x * 16 + local_x, 0, position.z * 16 + local_z),
                    BlockState::from_raw(1),
                )
                .unwrap();
        }
    }
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
    handle
}

fn generate_ready_chunk(
    chunks: &mut ChunkStore,
    generator: &mut LegacyOverworldGenerator,
    position: ChunkPos,
) -> ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    generator
        .populate_chunk_store(chunks, handle, position)
        .unwrap();
    for lifecycle in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
    handle
}

fn mesh_keys_for_window(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
    window: ChunkWindow,
    center: ChunkPos,
) -> Vec<MeshKey> {
    mesh_keys(chunks, handles, window, center, true)
}

fn unbounded_mesh_keys_for_window(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
    window: ChunkWindow,
    center: ChunkPos,
) -> Vec<MeshKey> {
    mesh_keys(chunks, handles, window, center, false)
}

fn mesh_keys(
    chunks: &ChunkStore,
    handles: &[ChunkHandle],
    window: ChunkWindow,
    center: ChunkPos,
    respect_window: bool,
) -> Vec<MeshKey> {
    let mut meshes = Vec::new();
    for &handle in handles {
        let position = chunks.position(handle).unwrap();
        if !window.contains(center, position) {
            continue;
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .unwrap()
                .is_none()
            {
                continue;
            }
            let mesh = if respect_window {
                ChunkMesh::build_in_window(
                    chunks,
                    handle,
                    section_y,
                    MESH_VERTEX_BUDGET,
                    window,
                    center,
                )
                .unwrap()
            } else {
                ChunkMesh::build(chunks, handle, section_y, MESH_VERTEX_BUDGET).unwrap()
            };
            if !mesh.vertices().is_empty() {
                meshes.push(MeshKey {
                    chunk: position,
                    section_y,
                    cutout: false,
                });
            }
            if !mesh.cutout_vertices().is_empty() {
                meshes.push(MeshKey {
                    chunk: position,
                    section_y,
                    cutout: true,
                });
            }
        }
    }
    meshes
}

fn mesh_count_for_window(
    chunks: &ChunkStore,
    handles: &[rustcraft_core::chunks::ChunkHandle],
    window: ChunkWindow,
    center: ChunkPos,
) -> usize {
    let mut count = 0;
    for &handle in handles {
        if !window.contains(center, chunks.position(handle).unwrap()) {
            continue;
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .unwrap()
                .is_none()
            {
                continue;
            }
            let mesh = ChunkMesh::build(chunks, handle, section_y, MESH_VERTEX_BUDGET).unwrap();
            count += usize::from(!mesh.vertices().is_empty());
            count += usize::from(!mesh.cutout_vertices().is_empty());
        }
    }
    count
}

fn find_safe_spawn(
    chunks: &ChunkStore,
    center_x: i32,
    center_z: i32,
) -> Option<rustcraft_core::math::DVec3> {
    for radius in 0..=16_i32 {
        for offset_z in -radius..=radius {
            for offset_x in -radius..=radius {
                if offset_x.abs().max(offset_z.abs()) != radius {
                    continue;
                }
                let x = center_x + offset_x;
                let z = center_z + offset_z;
                for ground_y in (0..254).rev() {
                    let ground = match chunks.block(BlockPos::new(x, ground_y, z)) {
                        rustcraft_core::chunks::BlockQuery::Loaded(block) => block,
                        _ => continue,
                    };
                    if ground.raw() == 0 || matches!(ground.legacy_id().raw(), 8..=11) {
                        continue;
                    }
                    if chunks.block(BlockPos::new(x, ground_y + 1, z))
                        != rustcraft_core::chunks::BlockQuery::Loaded(BlockState::from_raw(0))
                        || chunks.block(BlockPos::new(x, ground_y + 2, z))
                            != rustcraft_core::chunks::BlockQuery::Loaded(BlockState::from_raw(0))
                    {
                        continue;
                    }
                    return Some(rustcraft_core::math::DVec3::new(
                        f64::from(x) + 0.5,
                        f64::from(ground_y + 1),
                        f64::from(z) + 0.5,
                    ));
                }
            }
        }
    }
    None
}

#[test]
fn streaming_shift_reuses_evicted_slots_without_accepting_stale_jobs_and_refreshes_neighbor_meshes()
{
    const RESIDENT_CAPACITY: usize = 12;
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(
        RESIDENT_CAPACITY,
        RESIDENT_CAPACITY,
        RESIDENT_CAPACITY * 8192,
        1,
    ))
    .unwrap();
    let window = ChunkWindow::new(1).unwrap();
    let outgoing_position = ChunkPos::new(-1, -1);
    let outgoing = chunks.request_chunk(outgoing_position).unwrap();
    chunks
        .set_block(BlockPos::new(-16, 1, -16), BlockState::from_raw(1))
        .unwrap();
    chunks.enqueue_generation(outgoing).unwrap();
    let stale_job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(stale_job, GenerationOutcome::Succeeded)
        .unwrap();
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(outgoing, state).unwrap();
    }

    let mut handles = vec![outgoing];
    for z in -1..=1 {
        for x in -1..=1 {
            let position = ChunkPos::new(x, z);
            if position == outgoing_position {
                continue;
            }
            let block = (position == ChunkPos::new(1, 0))
                .then_some((BlockPos::new(31, 1, 0), BlockState::from_raw(1)));
            handles.push(load_stream_test_chunk(&mut chunks, position, block));
        }
    }
    assert_eq!(chunks.resident_chunk_count(), 9);

    let boundary_position = ChunkPos::new(1, 0);
    let boundary_handle = handles
        .iter()
        .copied()
        .find(|&handle| chunks.position(handle).ok() == Some(boundary_position))
        .unwrap();
    let mut boundary_mesh = ChunkMesh::build(&chunks, boundary_handle, 0, 36).unwrap();
    assert_eq!(boundary_mesh.vertices().len(), 36);
    assert!(!boundary_mesh.is_stale(&chunks));

    let mut transition = StreamingTransition::new(ChunkPos::new(0, 0));
    for (target, tick) in [(ChunkPos::new(1, 0), 1), (ChunkPos::new(2, 0), 2)] {
        transition.begin(target);
        let mut loads = [ChunkPos::new(0, 0); 3];
        let mut evictions = [ChunkPos::new(0, 0); 3];
        let mut reused_handle = None;
        let evict_count = loop {
            let current: Vec<_> = handles
                .iter()
                .map(|&handle| chunks.position(handle).unwrap())
                .collect();
            match transition
                .plan_step(window, &current, &mut loads, &mut evictions, tick)
                .unwrap()
            {
                StreamingStep::LoadChunk {
                    center,
                    position,
                    evict_count,
                } => {
                    assert_eq!(center, target);
                    assert_eq!(evict_count, 3);
                    assert!(
                        transition
                            .execute_load(center, position, tick, || {
                                let extra_block = (position == ChunkPos::new(2, 0))
                                    .then_some((BlockPos::new(32, 1, 0), BlockState::from_raw(1)));
                                handles.push(load_stream_test_chunk(
                                    &mut chunks,
                                    position,
                                    extra_block,
                                ));
                                Ok::<(), &'static str>(())
                            })
                            .unwrap()
                    );

                    if target == ChunkPos::new(1, 0) && position.x == 2 {
                        assert!(boundary_mesh.is_stale(&chunks));
                        boundary_mesh = ChunkMesh::build(&chunks, boundary_handle, 0, 36).unwrap();
                        if position == ChunkPos::new(2, 0) {
                            assert_eq!(boundary_mesh.vertices().len(), 30);
                        }
                    }
                    if target == ChunkPos::new(2, 0) && position == ChunkPos::new(3, -1) {
                        reused_handle = Some(
                            handles
                                .iter()
                                .copied()
                                .find(|&handle| chunks.position(handle).ok() == Some(position))
                                .unwrap(),
                        );
                    }
                }
                StreamingStep::ReadyToCommit {
                    center,
                    evict_count,
                } => {
                    assert_eq!(center, target);
                    break evict_count;
                }
                other => panic!("unexpected streaming step: {other:?}"),
            }
        };
        assert_eq!(evict_count, 3);
        if target == ChunkPos::new(2, 0) {
            assert_eq!(chunks.resident_chunk_count(), RESIDENT_CAPACITY);
            assert_eq!(
                chunks.position(outgoing),
                Err(rustcraft_core::chunks::ChunkError::StaleChunkHandle)
            );
            let reused_position = reused_handle.unwrap();
            assert_eq!(chunks.lifecycle(reused_position), Ok(ChunkLifecycle::Ready));
            assert_eq!(
                chunks.finish_generation_job(stale_job, GenerationOutcome::Succeeded),
                Err(rustcraft_core::chunks::ChunkError::StaleGenerationJob)
            );
            assert_eq!(
                chunks.position(reused_position).ok(),
                Some(ChunkPos::new(3, -1))
            );
            assert_eq!(chunks.lifecycle(reused_position), Ok(ChunkLifecycle::Ready));
        }

        for position in &evictions[..evict_count] {
            let handle = handles
                .iter()
                .copied()
                .find(|&handle| chunks.position(handle).ok() == Some(*position))
                .unwrap();
            if chunks.is_dirty(handle).unwrap() {
                chunks
                    .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
                    .unwrap();
                chunks
                    .advance_lifecycle(handle, ChunkLifecycle::Saving)
                    .unwrap();
                chunks.mark_saved_after_commit(handle).unwrap();
            }
        }
        assert!(
            transition
                .finish_precommit(target, evictions[0], tick, Ok::<(), &'static str>(()))
                .unwrap()
        );
        assert!(
            transition
                .preflight_meshes(target, || {
                    for z in target.z - 1..=target.z + 1 {
                        for x in target.x - 1..=target.x + 1 {
                            let position = ChunkPos::new(x, z);
                            let handle = handles
                                .iter()
                                .copied()
                                .find(|&handle| chunks.position(handle).ok() == Some(position))
                                .ok_or("target chunk missing")?;
                            ChunkMesh::build_in_window(&chunks, handle, 0, 36, window, target)
                                .map_err(|_| "target mesh failed")?;
                        }
                    }
                    Ok::<(), &'static str>(())
                })
                .unwrap()
        );
        assert!(
            transition
                .execute_mesh_commit(target, evictions[0], tick, |stage| match stage {
                    MeshReplacementStage::Replace | MeshReplacementStage::Restore => Ok(()),
                    MeshReplacementStage::Commit => chunks
                        .evict_clean_many(&evictions[..evict_count])
                        .map_err(|_| "stream eviction failed"),
                })
                .unwrap()
        );
        handles.retain(|&handle| chunks.position(handle).is_ok());
        assert_eq!(chunks.resident_chunk_count(), 9);
        assert_eq!(transition.committed_center(), target);
    }
}

fn load_stream_test_chunk(
    chunks: &mut ChunkStore,
    position: ChunkPos,
    extra_block: Option<(BlockPos, BlockState)>,
) -> ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    if let Some((block, state)) = extra_block {
        chunks.load_block(handle, block, state).unwrap();
    }
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, state).unwrap();
    }
    handle
}
