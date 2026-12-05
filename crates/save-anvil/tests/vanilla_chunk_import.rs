use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{BlockQuery, ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{BlockPos, ChunkPos, RegionChunkPos, RegionPos};
use rustcraft_save_anvil::{RegionFile, RegionLimits, import_region_chunk};

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to a verified private 1.5.2 save"]
fn imports_a_verified_vanilla_chunk_into_world_ready_chunk_store() {
    let source = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("verified private Minecraft 1.5.2 region file or directory");
    let source = std::path::PathBuf::from(source);
    let source = if source.is_absolute() {
        source
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source)
    };
    let paths = if source.is_dir() {
        let mut paths: Vec<_> = std::fs::read_dir(&source)
            .expect("read verified region directory")
            .map(|entry| entry.expect("read region entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "mca"))
            .collect();
        paths.sort();
        paths
    } else {
        vec![source]
    };
    assert!(!paths.is_empty(), "verified save has no .mca region files");

    for path in paths {
        let Some((region_x, region_z)) = path
            .file_stem()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("r."))
            .and_then(|coordinates| coordinates.split_once('.'))
            .and_then(|(x, z)| Some((x.parse::<i32>().ok()?, z.parse::<i32>().ok()?)))
        else {
            continue;
        };
        let bytes = std::fs::read(&path).expect("read source region without modifying it");
        let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
        for local_z in 0..32 {
            for local_x in 0..32 {
                if region.chunk(local_x, local_z).unwrap().is_none() {
                    continue;
                }
                let position = ChunkPos::from_region_local(
                    RegionPos::new(region_x, region_z),
                    RegionChunkPos::new(local_x, local_z).unwrap(),
                )
                .unwrap();
                let mut chunks = ChunkStore::new(
                    ChunkStoreConfig::new(1, 16, 16 * 8192, 1).with_light_budget(16, 16 * 4096),
                )
                .unwrap();
                let report = import_region_chunk(&bytes, position, &mut chunks)
                    .expect("decode actual saved chunk into ChunkStore");
                assert_eq!(report.position, position);
                assert!(report.section_count > 0);
                assert!(report.non_air_blocks > 0);
                assert_eq!(
                    chunks.lifecycle(report.handle),
                    Ok(ChunkLifecycle::Lighting)
                );
                assert!(!chunks.is_dirty(report.handle).unwrap());

                let mut counted_non_air = 0_u32;
                let mut sample = None;
                for y in 0..256 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let block = BlockPos::new(position.x * 16 + x, y, position.z * 16 + z);
                            let BlockQuery::Loaded(state) =
                                chunks.resident_block(report.handle, block).unwrap()
                            else {
                                panic!("resident chunk returned a non-loaded block");
                            };
                            if state.raw() != 0 {
                                counted_non_air += 1;
                                sample.get_or_insert((block, state));
                            }
                        }
                    }
                }
                assert_eq!(counted_non_air, report.non_air_blocks);
                assert_eq!(chunks.block(sample.unwrap().0), BlockQuery::Unloaded);
                for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                    chunks.advance_lifecycle(report.handle, next).unwrap();
                }
                let (sample_pos, sample_state) = sample.unwrap();
                assert_eq!(chunks.block(sample_pos), BlockQuery::Loaded(sample_state));
                assert_ne!(sample_state, BlockState::from_raw(0));
                let mut mesh_vertices = 0;
                let mut section_vertices = Vec::new();
                for section_y in 0..16 {
                    if chunks
                        .section_storage_kind(report.handle, section_y)
                        .unwrap()
                        .is_some()
                    {
                        let mesh = ChunkMesh::build(&chunks, report.handle, section_y, 32_768)
                            .expect("mesh imported saved section with oracle-backed shapes");
                        mesh_vertices += mesh.vertices().len();
                        section_vertices.push((section_y, mesh.vertices().len()));
                    }
                }
                assert!(mesh_vertices > 0);
                println!(
                    "imported and meshed saved chunk {position:?}: {} sections, {} non-air block states, {} Add arrays, {mesh_vertices} vertices per_section={section_vertices:?}, source {path:?}",
                    report.section_count, report.non_air_blocks, report.sections_with_add,
                );

                let mut nearby = ChunkStore::new(
                    ChunkStoreConfig::new(4, 64, 64 * 8192, 4).with_light_budget(64, 64 * 4096),
                )
                .unwrap();
                let mut nearby_chunks = Vec::new();
                for dz in 0..2 {
                    for dx in 0..2 {
                        let nearby_position = ChunkPos::new(position.x + dx, position.z + dz);
                        let nearby_report =
                            import_region_chunk(&bytes, nearby_position, &mut nearby)
                                .expect("import adjacent saved chunk for the world view");
                        nearby_chunks.push((nearby_report.handle, nearby_report.section_count));
                    }
                }
                for (handle, _) in &nearby_chunks {
                    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
                        nearby.advance_lifecycle(*handle, next).unwrap();
                    }
                }
                let mut nearby_sections = 0;
                let mut nearby_vertices = 0;
                for (handle, _) in nearby_chunks {
                    for section_y in 0..16 {
                        if nearby
                            .section_storage_kind(handle, section_y)
                            .unwrap()
                            .is_some()
                        {
                            let mesh = ChunkMesh::build(&nearby, handle, section_y, 8192)
                                .expect("mesh adjacent saved section within the runtime budget");
                            nearby_sections += 1;
                            nearby_vertices += mesh.vertices().len();
                        }
                    }
                }
                assert_eq!(nearby_sections, 18);
                assert!(nearby_vertices > mesh_vertices);
                println!("saved 2x2 view: {nearby_sections} sections, {nearby_vertices} vertices");
                return;
            }
        }
    }
    panic!("no chunk found in the verified 1.5.2 region input");
}

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to the verified private Minecraft 1.5.2 save"]
fn profiles_a_verified_saved_radius_one_window() {
    let source = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("verified private Minecraft 1.5.2 region file or directory");
    let source = std::path::PathBuf::from(source);
    let source = if source.is_absolute() {
        source
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source)
    };
    let path = if source.is_dir() {
        source.join("r.-1.-1.mca")
    } else {
        source
    };
    let bytes = std::fs::read(&path).expect("read verified region without modifying it");
    let center = ChunkPos::new(-24, -21);
    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(9, 144, 9 * 16 * 8192, 9).with_light_budget(9 * 16, 9 * 16 * 4096),
    )
    .unwrap();
    let mut handles = Vec::new();

    for z in (center.z - 1)..=(center.z + 1) {
        for x in (center.x - 1)..=(center.x + 1) {
            let position = ChunkPos::new(x, z);
            let report =
                import_region_chunk(&bytes, position, &mut chunks).unwrap_or_else(|error| {
                    panic!("saved radius-one window misses {position:?}: {error:?}")
                });
            handles.push((position, report.handle, report.section_count));
        }
    }
    for (_, handle, _) in &handles {
        for lifecycle in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
            chunks.advance_lifecycle(*handle, lifecycle).unwrap();
        }
    }

    let mut populated_sections = 0;
    let mut opaque_meshes = 0;
    let mut cutout_meshes = 0;
    let mut total_vertices = 0;
    let mut largest_section_mesh = 0;
    let mut largest_section_pass_mesh = 0;
    let mut chunk_report = Vec::new();
    let mut unsupported_sections = Vec::new();
    let mut plant_blocks = Vec::new();
    for (position, handle, imported_sections) in handles {
        let mut chunk_sections = 0;
        let mut chunk_vertices = 0;
        for y in 0..256 {
            for z in 0..16 {
                for x in 0..16 {
                    let block = BlockPos::new(position.x * 16 + x, y, position.z * 16 + z);
                    if let BlockQuery::Loaded(state) = chunks.resident_block(handle, block).unwrap()
                        && matches!(state.legacy_id().raw(), 31 | 83)
                    {
                        plant_blocks.push((block, state.legacy_id().raw(), state.metadata()));
                    }
                }
            }
        }
        for section_y in 0..16 {
            if chunks
                .section_storage_kind(handle, section_y)
                .unwrap()
                .is_none()
            {
                continue;
            }
            let mesh = match ChunkMesh::build(&chunks, handle, section_y, 8192) {
                Ok(mesh) => mesh,
                Err(error) => {
                    unsupported_sections.push((position, section_y, format!("{error:?}")));
                    continue;
                }
            };
            populated_sections += 1;
            chunk_sections += 1;
            let opaque_vertices = mesh.vertices().len();
            let cutout_vertices = mesh.cutout_vertices().len();
            let vertices = opaque_vertices + cutout_vertices;
            largest_section_mesh = largest_section_mesh.max(vertices);
            largest_section_pass_mesh = largest_section_pass_mesh
                .max(opaque_vertices)
                .max(cutout_vertices);
            if opaque_vertices != 0 {
                opaque_meshes += 1;
            }
            if cutout_vertices != 0 {
                cutout_meshes += 1;
            }
            total_vertices += vertices;
            chunk_vertices += vertices;
        }
        assert!(chunk_sections > 0);
        chunk_report.push((position, imported_sections, chunk_sections, chunk_vertices));
    }

    assert_eq!(chunks.resident_chunk_count(), 9);
    assert!(populated_sections >= 9);
    assert!(opaque_meshes > 0);
    assert!(cutout_meshes > 0);
    assert!(largest_section_mesh <= 8192);
    println!(
        "profiled 3x3 saved window centered at {center:?}: chunks=9, meshed_sections={populated_sections}, opaque_meshes={opaque_meshes}, cutout_meshes={cutout_meshes}, minimum_world_mesh_slots={}, total_vertices={total_vertices}, largest_section_mesh={largest_section_mesh}, largest_section_pass_mesh={largest_section_pass_mesh}, unsupported_sections={unsupported_sections:?}, plant_positions={plant_blocks:?}, per_chunk={chunk_report:?}, source={path:?}",
        opaque_meshes + cutout_meshes + 2
    );
    assert!(
        unsupported_sections.is_empty(),
        "all populated sections mesh with the supported 1.5.2 palette"
    );
}
