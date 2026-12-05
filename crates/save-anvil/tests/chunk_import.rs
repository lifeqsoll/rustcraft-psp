use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{BlockQuery, ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{
    ChunkImportError, ChunkSchemaError, CompressionKind, CompressionLimits, NamedTag, NbtLimits,
    SectionArrayField, Tag, TagType, compress, encode, import_region_chunk,
};

fn named(name: &str, payload: Tag) -> NamedTag {
    NamedTag::new(rustcraft_save_anvil::NbtString::from_utf8(name), payload)
}

fn packed_nibble(values: &mut [u8], index: usize, value: u8) {
    let slot = &mut values[index / 2];
    if index & 1 == 0 {
        *slot = (*slot & 0xf0) | (value & 0x0f);
    } else {
        *slot = (*slot & 0x0f) | ((value & 0x0f) << 4);
    }
}

fn chunk_document(position: ChunkPos, data_len: usize) -> NamedTag {
    let target_index = (3 * 16 + 4) * 16 + 5;
    let mut blocks = vec![0; 4096];
    let mut data = vec![0; data_len];
    let mut add = vec![0; 2048];
    blocks[0] = 1;
    packed_nibble(&mut data, 0, 3);
    if data_len == 2048 {
        blocks[target_index] = 44;
        packed_nibble(&mut data, target_index, 9);
        packed_nibble(&mut add, target_index, 1);
    }
    let mut section_fields = vec![
        named("Y", Tag::Byte(2)),
        named("Blocks", Tag::ByteArray(blocks)),
        named("Data", Tag::ByteArray(data)),
        named("BlockLight", Tag::ByteArray(vec![0; 2048])),
        named("SkyLight", Tag::ByteArray(vec![0; 2048])),
    ];
    if data_len == 2048 {
        section_fields.push(named("Add", Tag::ByteArray(add)));
    }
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
                        values: vec![Tag::Compound(section_fields)],
                    },
                ),
            ]),
        )]),
    )
}

fn region_for(document: &NamedTag, position: ChunkPos) -> Vec<u8> {
    let encoded = encode(document, NbtLimits::DEFAULT).unwrap();
    let compressed = compress(&encoded, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();
    let record_len = compressed.len() + 1;
    let sector_bytes = 4 + record_len;
    let sector_count = sector_bytes.div_ceil(4096);
    let mut bytes = vec![0; 8192 + sector_count * 4096];
    let (_, local) = position.region_and_local();
    let location_index = usize::from(local.x()) + usize::from(local.z()) * 32;
    let location_offset = location_index * 4;
    bytes[location_offset + 2] = 2;
    bytes[location_offset + 3] = sector_count as u8;
    bytes[8192..8196].copy_from_slice(&(record_len as u32).to_be_bytes());
    bytes[8196] = CompressionKind::Zlib as u8;
    bytes[8197..8197 + compressed.len()].copy_from_slice(&compressed);
    bytes
}

fn store() -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(1, 16, 16 * 8192, 1)).unwrap()
}

#[test]
fn imports_legacy_ids_metadata_and_add_nibbles_into_a_hidden_clean_chunk() {
    let position = ChunkPos::new(-1, 0);
    let region = region_for(&chunk_document(position, 2048), position);
    let mut chunks = store();

    let report = import_region_chunk(&region, position, &mut chunks).unwrap();

    assert_eq!(report.position, position);
    assert_eq!(report.section_count, 1);
    assert_eq!(report.non_air_blocks, 2);
    assert_eq!(report.sections_with_add, 1);
    assert_eq!(
        chunks.lifecycle(report.handle),
        Ok(ChunkLifecycle::Lighting)
    );
    assert!(!chunks.is_dirty(report.handle).unwrap());
    assert_eq!(
        chunks.block(BlockPos::new(-16, 32, 0)),
        BlockQuery::Unloaded
    );
    assert_eq!(
        chunks.resident_block(report.handle, BlockPos::new(-16, 32, 0)),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0x3001)))
    );
    assert_eq!(
        chunks.resident_block(report.handle, BlockPos::new(-11, 35, 4)),
        Ok(BlockQuery::Loaded(BlockState::from_raw(0x912c)))
    );

    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        chunks.advance_lifecycle(report.handle, next).unwrap();
    }
    assert_eq!(
        chunks.block(BlockPos::new(-11, 35, 4)),
        BlockQuery::Loaded(BlockState::from_raw(0x912c))
    );
}

#[test]
fn malformed_section_arrays_fail_before_a_chunk_is_requested() {
    let position = ChunkPos::new(0, 0);
    let region = region_for(&chunk_document(position, 2047), position);
    let mut chunks = store();

    assert_eq!(
        import_region_chunk(&region, position, &mut chunks),
        Err(ChunkImportError::Schema(
            ChunkSchemaError::InvalidArrayLength {
                field: SectionArrayField::Data,
                actual: 2047,
                expected: 2048,
            }
        ))
    );
    assert_eq!(chunks.resident_chunk_count(), 0);
}

#[test]
fn chunk_coordinates_are_checked_before_resident_storage_changes() {
    let requested = ChunkPos::new(1, 0);
    let wrong_data = ChunkPos::new(0, 0);
    let region = region_for(&chunk_document(wrong_data, 2048), requested);
    let mut chunks = store();

    assert_eq!(
        import_region_chunk(&region, requested, &mut chunks),
        Err(ChunkImportError::Schema(
            ChunkSchemaError::CoordinateMismatch
        ))
    );
    assert_eq!(chunks.resident_chunk_count(), 0);
}
