use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::streaming::{ChunkWindow, StreamingTransition};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;

const RESIDENT_CHUNKS: usize = 12;
const MESH_VERTEX_BUDGET: usize = 8192;
const RUNTIME_MESH_CAPACITY: usize = 48;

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
