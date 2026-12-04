extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, LegacyChunkNbtMetadata, LegacyScheduledBlockTick,
    LegacySectionLightArrays, NamedTag, NbtLimits, NbtString, RegionFile, RegionLimits, Tag,
    TagType, build_legacy_chunk_nbt, compress, decode, encode, export_chunk_block_arrays,
    import_region_chunk,
};

const CHUNK: ChunkPos = ChunkPos::new(-2, -1);
const SECTOR_BYTES: usize = 4096;
const REGION_HEADER_BYTES: usize = 8192;

fn named(name: &str, value: Tag) -> NamedTag {
    NamedTag::new(NbtString::from_utf8(name), value)
}

fn ready_chunk() -> (ChunkStore, rustcraft_core::chunks::ChunkHandle) {
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 32, 32 * 8192, 1)).unwrap();
    let handle = chunks.request_chunk(CHUNK).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .load_block(
            handle,
            BlockPos::new(-32, 0, -16),
            BlockState::from_raw(0x1001),
        )
        .unwrap();
    chunks
        .load_block(
            handle,
            BlockPos::new(-31, 0, -16),
            BlockState::from_raw(0xa12c),
        )
        .unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    (chunks, handle)
}

fn lighting(y: u8, block_light: u8, sky_light: u8) -> LegacySectionLightArrays {
    let mut block = vec![0; 2048];
    let mut sky = vec![0; 2048];
    block[0] = block_light;
    sky[0] = sky_light;
    LegacySectionLightArrays {
        y,
        block_light: block,
        sky_light: sky,
    }
}

fn metadata() -> LegacyChunkNbtMetadata {
    LegacyChunkNbtMetadata {
        last_update: 123_456,
        terrain_populated: true,
        height_map: vec![0; 256],
        biomes: vec![1; 256],
        entities: Vec::new(),
        tile_entities: Vec::new(),
        pending_ticks: Some(vec![LegacyScheduledBlockTick {
            block_id: 8,
            position: BlockPos::new(-30, 70, -15),
            delay: 25,
            priority: 1,
        }]),
    }
}

fn region_with_chunk(chunk_nbt: &NamedTag, position: ChunkPos) -> Vec<u8> {
    let nbt = encode(chunk_nbt, NbtLimits::DEFAULT).unwrap();
    let compressed = compress(&nbt, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();
    let record_length = compressed.len() + 1;
    let sector_count = (record_length + 4).div_ceil(SECTOR_BYTES);
    let mut region = vec![0; REGION_HEADER_BYTES + sector_count * SECTOR_BYTES];
    let (_, local) = position.region_and_local();
    let index = local.region_index();
    let header = index * 4;
    region[header..header + 4].copy_from_slice(&[0, 0, 2, sector_count as u8]);
    region[SECTOR_BYTES + header..SECTOR_BYTES + header + 4]
        .copy_from_slice(&777_u32.to_be_bytes());
    region[REGION_HEADER_BYTES..REGION_HEADER_BYTES + 4]
        .copy_from_slice(&(record_length as u32).to_be_bytes());
    region[REGION_HEADER_BYTES + 4] = CompressionKind::Zlib as u8;
    region[REGION_HEADER_BYTES + 5..REGION_HEADER_BYTES + 5 + compressed.len()]
        .copy_from_slice(&compressed);
    region
}

fn level_fields(root: &NamedTag) -> &[NamedTag] {
    let Tag::Compound(root_fields) = &root.payload else {
        panic!("root NBT tag is not a compound");
    };
    let level = root_fields
        .iter()
        .find(|field| field.name.as_utf16() == "Level".encode_utf16().collect::<Vec<_>>())
        .expect("Level compound is present");
    let Tag::Compound(fields) = &level.payload else {
        panic!("Level is not a compound");
    };
    fields
}

fn field<'a>(fields: &'a [NamedTag], key: &str) -> &'a Tag {
    fields
        .iter()
        .find(|field| field.name.as_utf16() == key.encode_utf16().collect::<Vec<_>>())
        .map(|field| &field.payload)
        .unwrap_or_else(|| panic!("missing NBT field {key}"))
}

#[test]
fn emits_verified_152_fields_and_roundtrips_blocks_through_region_import() {
    let (chunks, handle) = ready_chunk();
    let block_arrays = export_chunk_block_arrays(&chunks, handle).unwrap();
    let mut height_map = vec![0; 256];
    height_map[0] = 1;
    let mut chunk_metadata = metadata();
    chunk_metadata.height_map = height_map;
    let document = build_legacy_chunk_nbt(
        block_arrays,
        vec![lighting(3, 0x03, 0x30), lighting(0, 0x0f, 0xf0)],
        chunk_metadata,
        NbtLimits::DEFAULT,
    )
    .unwrap();

    let encoded = encode(&document, NbtLimits::DEFAULT).unwrap();
    let decoded = decode(&encoded, NbtLimits::DEFAULT).unwrap();
    assert!(decoded.name.as_utf16().is_empty());
    let fields = level_fields(&decoded);
    assert_eq!(field(fields, "xPos"), &Tag::Int(CHUNK.x));
    assert_eq!(field(fields, "zPos"), &Tag::Int(CHUNK.z));
    assert_eq!(field(fields, "LastUpdate"), &Tag::Long(123_456));
    assert_eq!(field(fields, "TerrainPopulated"), &Tag::Byte(1));
    assert_eq!(
        field(fields, "HeightMap"),
        &Tag::IntArray({
            let mut heights = vec![0; 256];
            heights[0] = 1;
            heights
        })
    );
    assert_eq!(field(fields, "Biomes"), &Tag::ByteArray(vec![1; 256]));
    assert_eq!(
        field(fields, "Entities"),
        &Tag::List {
            element_type: TagType::Byte,
            values: Vec::new(),
        }
    );
    assert_eq!(
        field(fields, "TileEntities"),
        &Tag::List {
            element_type: TagType::Byte,
            values: Vec::new(),
        }
    );
    let Tag::List {
        element_type: TagType::Compound,
        values: sections,
    } = field(fields, "Sections")
    else {
        panic!("Sections is not a compound list");
    };
    assert_eq!(sections.len(), 2);
    let Tag::Compound(section_zero) = &sections[0] else {
        panic!("section 0 is not a compound");
    };
    let Tag::Compound(section_three) = &sections[1] else {
        panic!("section 3 is not a compound");
    };
    assert_eq!(field(section_zero, "Y"), &Tag::Byte(0));
    assert_eq!(field(section_three, "Y"), &Tag::Byte(3));
    assert_eq!(
        field(section_three, "Blocks"),
        &Tag::ByteArray(vec![0; 4096])
    );
    assert_eq!(field(section_three, "Data"), &Tag::ByteArray(vec![0; 2048]));
    assert!(
        !section_three
            .iter()
            .any(|field| field.name.as_utf16() == "Add".encode_utf16().collect::<Vec<_>>())
    );
    assert_eq!(
        field(section_zero, "Blocks"),
        &Tag::ByteArray({
            let export = export_chunk_block_arrays(&chunks, handle).unwrap();
            export.sections[0].blocks.clone()
        })
    );
    assert!(matches!(field(section_zero, "Add"), Tag::ByteArray(values) if values.len() == 2048));
    assert!(matches!(field(section_zero, "Data"), Tag::ByteArray(values) if values.len() == 2048));
    assert_eq!(
        field(section_zero, "BlockLight"),
        &Tag::ByteArray({
            let mut values = vec![0; 2048];
            values[0] = 0x0f;
            values
        })
    );
    assert_eq!(
        field(section_zero, "SkyLight"),
        &Tag::ByteArray({
            let mut values = vec![0; 2048];
            values[0] = 0xf0;
            values
        })
    );
    assert_eq!(
        field(fields, "TileTicks"),
        &Tag::List {
            element_type: TagType::Compound,
            values: vec![Tag::Compound(vec![
                named("i", Tag::Int(8)),
                named("x", Tag::Int(-30)),
                named("y", Tag::Int(70)),
                named("z", Tag::Int(-15)),
                named("t", Tag::Int(25)),
                named("p", Tag::Int(1)),
            ])],
        }
    );

    let region = region_with_chunk(&decoded, CHUNK);
    RegionFile::parse(&region, RegionLimits::DEFAULT).unwrap();
    let mut imported = ChunkStore::new(ChunkStoreConfig::new(1, 32, 32 * 8192, 1)).unwrap();
    let report = import_region_chunk(&region, CHUNK, &mut imported).unwrap();
    assert_eq!(report.section_count, 2);
    assert_eq!(report.non_air_blocks, 2);
    assert_eq!(
        imported.resident_block(report.handle, BlockPos::new(-31, 0, -16)),
        Ok(rustcraft_core::chunks::BlockQuery::Loaded(
            BlockState::from_raw(0xa12c)
        ))
    );
    assert_eq!(
        imported.lifecycle(report.handle),
        Ok(ChunkLifecycle::Lighting)
    );
}

#[test]
fn writes_compounds_for_nonempty_entity_lists_and_omits_absent_tile_ticks() {
    let (chunks, handle) = ready_chunk();
    let entity = Tag::Compound(vec![named("id", Tag::String(NbtString::from_utf8("Pig")))]);
    let tile = Tag::Compound(vec![named(
        "id",
        Tag::String(NbtString::from_utf8("Chest")),
    )]);
    let mut chunk_metadata = metadata();
    chunk_metadata.entities.push(entity.clone());
    chunk_metadata.tile_entities.push(tile.clone());
    chunk_metadata.pending_ticks = None;
    let document = build_legacy_chunk_nbt(
        export_chunk_block_arrays(&chunks, handle).unwrap(),
        vec![lighting(0, 0, 0)],
        chunk_metadata,
        NbtLimits::DEFAULT,
    )
    .unwrap();
    let encoded = encode(&document, NbtLimits::DEFAULT).unwrap();
    let decoded = decode(&encoded, NbtLimits::DEFAULT).unwrap();
    let fields = level_fields(&decoded);
    assert_eq!(
        field(fields, "Entities"),
        &Tag::List {
            element_type: TagType::Compound,
            values: vec![entity],
        }
    );
    assert_eq!(
        field(fields, "TileEntities"),
        &Tag::List {
            element_type: TagType::Compound,
            values: vec![tile],
        }
    );
    assert!(
        !fields
            .iter()
            .any(|field| field.name.as_utf16() == "TileTicks".encode_utf16().collect::<Vec<_>>())
    );
}

#[test]
fn rejects_missing_or_malformed_save_data() {
    let (chunks, handle) = ready_chunk();
    let block_arrays = export_chunk_block_arrays(&chunks, handle).unwrap();
    let mut bad_height = metadata();
    bad_height.height_map.pop();
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            bad_height,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut out_of_range_height = metadata();
    out_of_range_height.height_map[17] = 257;
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            out_of_range_height,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_biomes = metadata();
    bad_biomes.biomes.clear();
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            bad_biomes,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_blocks = block_arrays.clone();
    bad_blocks.sections[0].blocks.pop();
    assert!(
        build_legacy_chunk_nbt(
            bad_blocks,
            vec![lighting(0, 0, 0)],
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_data = block_arrays.clone();
    bad_data.sections[0].data.pop();
    assert!(
        build_legacy_chunk_nbt(
            bad_data,
            vec![lighting(0, 0, 0)],
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_add = block_arrays.clone();
    bad_add.sections[0].add.as_mut().unwrap().pop();
    assert!(
        build_legacy_chunk_nbt(
            bad_add,
            vec![lighting(0, 0, 0)],
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_light = lighting(0, 0, 0);
    bad_light.sky_light.pop();
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![bad_light],
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut duplicate_blocks = block_arrays.clone();
    duplicate_blocks
        .sections
        .push(duplicate_blocks.sections[0].clone());
    assert!(matches!(
        build_legacy_chunk_nbt(
            duplicate_blocks,
            vec![lighting(0, 0, 0)],
            metadata(),
            NbtLimits::DEFAULT,
        ),
        Err(rustcraft_save_anvil::ChunkNbtBuildError::DuplicateSection(
            0
        ))
    ));

    let mut bad_entities = metadata();
    bad_entities.entities.push(Tag::Int(7));
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            bad_entities,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut bad_tile_entities = metadata();
    bad_tile_entities.tile_entities.push(Tag::Byte(1));
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            bad_tile_entities,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            Vec::new(),
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0), lighting(0, 0, 0)],
            metadata(),
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut out_of_chunk_tick = metadata();
    out_of_chunk_tick.pending_ticks = Some(vec![LegacyScheduledBlockTick {
        block_id: 8,
        position: BlockPos::new(0, 70, 0),
        delay: 25,
        priority: 1,
    }]);
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            out_of_chunk_tick,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut invalid_block_id = metadata();
    invalid_block_id.pending_ticks = Some(vec![LegacyScheduledBlockTick {
        block_id: 4096,
        position: BlockPos::new(-30, 70, -15),
        delay: 25,
        priority: 1,
    }]);
    assert!(
        build_legacy_chunk_nbt(
            block_arrays.clone(),
            vec![lighting(0, 0, 0)],
            invalid_block_id,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );

    let mut invalid_tick_y = metadata();
    invalid_tick_y.pending_ticks = Some(vec![LegacyScheduledBlockTick {
        block_id: 8,
        position: BlockPos::new(-30, 256, -15),
        delay: 25,
        priority: 1,
    }]);
    assert!(
        build_legacy_chunk_nbt(
            block_arrays,
            vec![lighting(0, 0, 0)],
            invalid_tick_y,
            NbtLimits::DEFAULT,
        )
        .is_err()
    );
}

#[test]
fn keeps_an_explicit_empty_tick_list_distinct_from_absent_ticks() {
    let (chunks, handle) = ready_chunk();
    let mut chunk_metadata = metadata();
    chunk_metadata.pending_ticks = Some(Vec::new());
    let document = build_legacy_chunk_nbt(
        export_chunk_block_arrays(&chunks, handle).unwrap(),
        vec![lighting(0, 0, 0)],
        chunk_metadata,
        NbtLimits::DEFAULT,
    )
    .unwrap();
    let fields = level_fields(&document);
    assert_eq!(
        field(fields, "TileTicks"),
        &Tag::List {
            element_type: TagType::Byte,
            values: Vec::new(),
        }
    );
}

#[test]
fn rejects_unrepresentable_chunk_coordinates_and_too_small_array_limits() {
    let mut no_ticks = metadata();
    no_ticks.pending_ticks = None;
    let unrepresentable = rustcraft_save_anvil::LegacyChunkBlockArrays {
        position: ChunkPos::new(i32::MAX, 0),
        sections: Vec::new(),
    };
    assert_eq!(
        build_legacy_chunk_nbt(unrepresentable, Vec::new(), no_ticks, NbtLimits::DEFAULT,),
        Err(rustcraft_save_anvil::ChunkNbtBuildError::ChunkCoordinateOutOfRange)
    );

    let (chunks, handle) = ready_chunk();
    let limited = NbtLimits {
        max_collection_len: 4095,
        ..NbtLimits::DEFAULT
    };
    assert!(matches!(
        build_legacy_chunk_nbt(
            export_chunk_block_arrays(&chunks, handle).unwrap(),
            vec![lighting(0, 0, 0)],
            metadata(),
            limited,
        ),
        Err(rustcraft_save_anvil::ChunkNbtBuildError::Nbt(_))
    ));
}
