use rustcraft_core::blocks::BlockState;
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
                let mut chunks =
                    ChunkStore::new(ChunkStoreConfig::new(1, 16, 16 * 8192, 1)).unwrap();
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
                println!(
                    "imported saved chunk {position:?}: {} sections, {} non-air block states, {} Add arrays, source {path:?}",
                    report.section_count, report.non_air_blocks, report.sections_with_add
                );
                return;
            }
        }
    }
    panic!("no chunk found in the verified 1.5.2 region input");
}
