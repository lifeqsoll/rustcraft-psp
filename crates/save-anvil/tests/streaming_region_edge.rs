use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::ChunkMesh;
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::streaming::{ChunkWindow, StreamingStep, StreamingTransition};
use rustcraft_core::world::{BlockPos, ChunkPos, RegionPos};
use rustcraft_save_anvil::{
    CachedRegion, CompressionKind, CompressionLimits, NamedTag, NbtLimits, Tag, TagType, compress,
    encode, import_region_chunk, region_cache_hit, replace_region_cache,
};

const REGION_HEADER_BYTES: usize = 8192;
const SECTOR_BYTES: usize = 4096;
const VERTEX_BUDGET: usize = 8192;

fn named(name: &str, payload: Tag) -> NamedTag {
    NamedTag::new(rustcraft_save_anvil::NbtString::from_utf8(name), payload)
}

fn chunk_document(position: ChunkPos) -> NamedTag {
    let mut blocks = vec![0; 4096];
    blocks[0] = 1;
    NamedTag::new(
        rustcraft_save_anvil::NbtString::default(),
        Tag::Compound(vec![named(
            "Level",
            Tag::Compound(vec![
                named("xPos", Tag::Int(position.x)),
                named("zPos", Tag::Int(position.z)),
                named(
                    "Sections",
                    Tag::List {
                        element_type: TagType::Compound,
                        values: vec![Tag::Compound(vec![
                            named("Y", Tag::Byte(2)),
                            named("Blocks", Tag::ByteArray(blocks)),
                            named("Data", Tag::ByteArray(vec![0; 2048])),
                            named("BlockLight", Tag::ByteArray(vec![0; 2048])),
                            named("SkyLight", Tag::ByteArray(vec![0; 2048])),
                        ])],
                    },
                ),
            ]),
        )]),
    )
}

fn region_file(region_position: RegionPos, positions: &[ChunkPos]) -> Vec<u8> {
    let mut bytes = vec![0; REGION_HEADER_BYTES];
    let mut next_sector = 2_usize;

    for &position in positions {
        let (actual_region, local) = position.region_and_local();
        assert_eq!(actual_region, region_position);

        let encoded = encode(&chunk_document(position), NbtLimits::DEFAULT).unwrap();
        let compressed =
            compress(&encoded, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();
        let record_length = compressed.len() + 1;
        let sector_count = (4 + record_length).div_ceil(SECTOR_BYTES);
        let sector_start = next_sector * SECTOR_BYTES;
        bytes.resize(sector_start + sector_count * SECTOR_BYTES, 0);

        let index = local.region_index();
        let location = index * 4;
        bytes[location] = (next_sector >> 16) as u8;
        bytes[location + 1] = (next_sector >> 8) as u8;
        bytes[location + 2] = next_sector as u8;
        bytes[location + 3] = sector_count as u8;
        let timestamp = SECTOR_BYTES + location;
        bytes[timestamp..timestamp + 4].copy_from_slice(&1_u32.to_be_bytes());

        bytes[sector_start..sector_start + 4]
            .copy_from_slice(&(record_length as u32).to_be_bytes());
        bytes[sector_start + 4] = CompressionKind::Zlib as u8;
        bytes[sector_start + 5..sector_start + 5 + compressed.len()].copy_from_slice(&compressed);
        next_sector += sector_count;
    }

    bytes
}

fn advance_to_ready(chunks: &mut ChunkStore, handle: rustcraft_core::chunks::ChunkHandle) {
    for lifecycle in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        chunks.advance_lifecycle(handle, lifecycle).unwrap();
    }
}

fn positions_for(center: ChunkPos) -> Vec<ChunkPos> {
    (-1..=1)
        .flat_map(|dz| (-1..=1).map(move |dx| ChunkPos::new(center.x + dx, center.z + dz)))
        .collect()
}

#[test]
fn staged_streaming_load_switches_signed_anvil_region_before_mesh_commit() {
    let old_center = ChunkPos::new(-2, 1);
    let new_center = ChunkPos::new(-1, 1);
    let window = ChunkWindow::new(1).unwrap();
    let outgoing = positions_for(old_center);
    let incoming = positions_for(new_center);
    let old_region_position = RegionPos::new(-1, 0);
    let new_region_position = RegionPos::new(0, 0);
    let old_region = region_file(old_region_position, &outgoing);
    let new_region = region_file(
        new_region_position,
        &incoming
            .iter()
            .copied()
            .filter(|position| position.x == 0)
            .collect::<Vec<_>>(),
    );

    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(12, 12 * 16, 12 * 16 * VERTEX_BUDGET, 12)
            .with_light_budget(12 * 16, 12 * 16 * 4096),
    )
    .unwrap();
    let mut handles = Vec::with_capacity(12);
    for position in outgoing {
        let report = import_region_chunk(&old_region, position, &mut chunks).unwrap();
        advance_to_ready(&mut chunks, report.handle);
        handles.push(report.handle);
    }

    let mut transition = StreamingTransition::new(old_center);
    transition.begin(new_center);
    assert!(!region_cache_hit(None, old_region_position));
    let mut cached_region = Some(old_region_position);
    let mut region_cache_switches = 0;
    let mut loaded_positions = Vec::new();
    let evict_count = loop {
        let current: Vec<_> = handles
            .iter()
            .map(|&handle| chunks.position(handle).unwrap())
            .collect();
        let mut load_buffer = [ChunkPos::new(0, 0); 3];
        let mut eviction_buffer = [ChunkPos::new(0, 0); 3];
        match transition
            .plan_step(window, &current, &mut load_buffer, &mut eviction_buffer, 1)
            .unwrap()
        {
            StreamingStep::LoadChunk {
                center,
                position,
                evict_count,
            } => {
                assert_eq!(center, new_center);
                assert_eq!(evict_count, 3);
                let (region_position, _) = position.region_and_local();
                assert_eq!(region_position, new_region_position);
                if !region_cache_hit(cached_region, region_position) {
                    cached_region = Some(region_position);
                    region_cache_switches += 1;
                }
                let report = transition
                    .execute_load(center, position, 1, || {
                        let report = import_region_chunk(&new_region, position, &mut chunks)
                            .map_err(|_| "Anvil region load failed")?;
                        advance_to_ready(&mut chunks, report.handle);
                        handles.push(report.handle);
                        Ok::<(), &'static str>(())
                    })
                    .unwrap();
                assert!(report);
                loaded_positions.push(position);
                assert!(chunks.resident_chunk_count() <= 12);
            }
            StreamingStep::ReadyToCommit {
                center,
                evict_count,
            } => {
                assert_eq!(center, new_center);
                break evict_count;
            }
            other => panic!("unexpected streaming transition state: {other:?}"),
        }
    };

    assert_eq!(loaded_positions.len(), 3);
    assert!(loaded_positions.iter().all(|position| position.x == 0));
    assert_eq!(region_cache_switches, 1);
    assert!(region_cache_hit(cached_region, new_region_position));
    assert!(!region_cache_hit(cached_region, old_region_position));
    assert_eq!(evict_count, 3);
    assert_eq!(chunks.resident_chunk_count(), 12);
    assert!(
        transition
            .finish_precommit(new_center, ChunkPos::new(-3, 1), 1, Ok::<(), ()>(()))
            .unwrap()
    );
    assert!(
        transition
            .preflight_meshes(new_center, || {
                for position in incoming.iter().copied() {
                    let handle = *handles
                        .iter()
                        .find(|&&handle| chunks.position(handle).ok() == Some(position))
                        .ok_or("target chunk missing before mesh preflight")?;
                    ChunkMesh::build(&chunks, handle, 2, VERTEX_BUDGET)
                        .map_err(|_| "target mesh could not be built")?;
                }
                Ok::<(), &'static str>(())
            })
            .unwrap()
    );
    assert!(transition.commit(new_center));

    for &handle in &handles {
        if chunks.position(handle).unwrap().x == -3 {
            chunks.evict_clean(handle).unwrap();
        }
    }
    handles.retain(|&handle| chunks.position(handle).is_ok());

    assert_eq!(chunks.resident_chunk_count(), 9);
    assert_eq!(transition.committed_center(), new_center);
    assert_eq!(
        chunks.block(BlockPos::new(0, 32, 0)),
        rustcraft_core::chunks::BlockQuery::Loaded(BlockState::from_raw(1))
    );
    assert!(
        incoming
            .iter()
            .all(|position| handles.iter().any(|&handle| {
                chunks.position(handle).ok() == Some(*position)
                    && chunks.lifecycle(handle) == Ok(ChunkLifecycle::Ready)
            }))
    );
}

#[test]
fn replacing_signed_region_cache_loads_chunk_from_new_region_bytes() {
    let old_position = RegionPos::new(-1, 0);
    let new_position = RegionPos::new(0, 0);
    let new_chunk = ChunkPos::new(0, 0);
    let old_bytes = region_file(old_position, &[ChunkPos::new(-1, 0)]);
    let new_bytes = region_file(new_position, &[new_chunk]);
    let mut cache = Some(CachedRegion::new(old_position, old_bytes.clone()));

    assert!(region_cache_hit(
        cache.as_ref().map(CachedRegion::position),
        old_position
    ));
    assert!(!region_cache_hit(
        cache.as_ref().map(CachedRegion::position),
        new_position
    ));

    let evicted = replace_region_cache(&mut cache, new_position, new_bytes.clone()).unwrap();
    assert_eq!(evicted.position(), old_position);
    assert_eq!(evicted.bytes(), old_bytes);

    let cached = cache.as_ref().unwrap();
    assert_eq!(cached.position(), new_position);
    assert_eq!(cached.bytes(), new_bytes);
    assert!(region_cache_hit(
        cache.as_ref().map(CachedRegion::position),
        new_position
    ));

    let mut chunks = ChunkStore::new(
        ChunkStoreConfig::new(1, 16, 16 * VERTEX_BUDGET, 1).with_light_budget(16, 16 * 4096),
    )
    .unwrap();
    chunks.request_chunk(new_chunk).unwrap();
    let report = import_region_chunk(cached.bytes(), new_chunk, &mut chunks).unwrap();
    advance_to_ready(&mut chunks, report.handle);
    assert_eq!(
        chunks.block(BlockPos::new(0, 32, 0)),
        rustcraft_core::chunks::BlockQuery::Loaded(BlockState::from_raw(1))
    );
}
