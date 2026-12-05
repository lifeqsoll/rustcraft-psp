extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{BlockQuery, ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{
    ChunkExportError, CompressionKind, CompressionLimits, NamedTag, NbtLimits, NbtString, Tag,
    TagType, compress, encode, export_chunk_block_arrays, import_region_chunk,
};

const SECTOR_BYTES: usize = 4096;
const REGION_HEADER_BYTES: usize = 8192;
const CHUNK: ChunkPos = ChunkPos::new(-2, -1);

fn store(max_chunks: usize) -> ChunkStore {
    ChunkStore::new(ChunkStoreConfig::new(max_chunks, 32, 32 * 8192, 1)).unwrap()
}

fn state(id: u16, metadata: u8) -> BlockState {
    BlockState::from_raw((u16::from(metadata) << 12) | id)
}

fn export_document(export: &rustcraft_save_anvil::LegacyChunkBlockArrays) -> NamedTag {
    let sections = export
        .sections
        .iter()
        .map(|section| {
            let mut fields = vec![
                NamedTag::new(NbtString::from_utf8("Y"), Tag::Byte(section.y as i8)),
                NamedTag::new(
                    NbtString::from_utf8("Blocks"),
                    Tag::ByteArray(section.blocks.clone()),
                ),
                NamedTag::new(
                    NbtString::from_utf8("Data"),
                    Tag::ByteArray(section.data.clone()),
                ),
                NamedTag::new(
                    NbtString::from_utf8("BlockLight"),
                    Tag::ByteArray(vec![0; 2048]),
                ),
                NamedTag::new(
                    NbtString::from_utf8("SkyLight"),
                    Tag::ByteArray(vec![0; 2048]),
                ),
            ];
            if let Some(add) = &section.add {
                fields.push(NamedTag::new(
                    NbtString::from_utf8("Add"),
                    Tag::ByteArray(add.clone()),
                ));
            }
            Tag::Compound(fields)
        })
        .collect::<Vec<_>>();
    NamedTag::new(
        NbtString::default(),
        Tag::Compound(vec![NamedTag::new(
            NbtString::from_utf8("Level"),
            Tag::Compound(vec![
                NamedTag::new(NbtString::from_utf8("xPos"), Tag::Int(export.position.x)),
                NamedTag::new(NbtString::from_utf8("zPos"), Tag::Int(export.position.z)),
                NamedTag::new(
                    NbtString::from_utf8("Sections"),
                    Tag::List {
                        element_type: TagType::Compound,
                        values: sections,
                    },
                ),
            ]),
        )]),
    )
}

fn region_with_chunk(chunk: &NamedTag, position: ChunkPos) -> Vec<u8> {
    let nbt = encode(chunk, NbtLimits::DEFAULT).unwrap();
    let compressed = compress(&nbt, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();
    let record_length = compressed.len() + 1;
    let sector_count = (record_length + 4).div_ceil(SECTOR_BYTES);
    let mut bytes = vec![0; REGION_HEADER_BYTES + sector_count * SECTOR_BYTES];
    let (_, local) = position.region_and_local();
    let header_index = local.region_index();
    let header_offset = header_index * 4;
    let sector_offset = 2_u32;
    bytes[header_offset..header_offset + 4].copy_from_slice(&[
        0,
        0,
        sector_offset as u8,
        sector_count as u8,
    ]);
    bytes[SECTOR_BYTES + header_offset..SECTOR_BYTES + header_offset + 4]
        .copy_from_slice(&1234_u32.to_be_bytes());
    let record = REGION_HEADER_BYTES;
    bytes[record..record + 4].copy_from_slice(&(record_length as u32).to_be_bytes());
    bytes[record + 4] = CompressionKind::Zlib as u8;
    bytes[record + 5..record + 5 + compressed.len()].copy_from_slice(&compressed);
    bytes
}

#[test]
fn exports_legacy_arrays_and_roundtrips_through_the_region_importer() {
    let mut chunks = store(1);
    let handle = chunks.request_chunk(CHUNK).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    chunks
        .load_block(handle, BlockPos::new(-32, 0, -16), state(1, 1))
        .unwrap();
    chunks
        .load_block(handle, BlockPos::new(-31, 0, -16), state(2, 2))
        .unwrap();
    chunks
        .load_block(handle, BlockPos::new(-30, 0, -16), state(300, 10))
        .unwrap();
    chunks
        .load_block(handle, BlockPos::new(-29, 0, -16), state(512, 3))
        .unwrap();
    chunks
        .load_block(handle, BlockPos::new(-17, 55, -1), state(159, 15))
        .unwrap();
    for next in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, next).unwrap();
    }
    chunks.mark_dirty(handle).unwrap();

    let exported = export_chunk_block_arrays(&chunks, handle).unwrap();
    assert_eq!(exported.position, CHUNK);
    assert_eq!(
        exported
            .sections
            .iter()
            .map(|section| section.y)
            .collect::<Vec<_>>(),
        [0, 3]
    );
    assert!(
        chunks.is_dirty(handle).unwrap(),
        "export must not clear dirty state"
    );

    let section_zero = &exported.sections[0];
    assert_eq!(section_zero.blocks.len(), 4096);
    assert_eq!(section_zero.data.len(), 2048);
    assert_eq!(section_zero.blocks[0..4], [1, 2, 44, 0]);
    assert_eq!(section_zero.data[0], 0x21);
    assert_eq!(section_zero.data[1], 0x3a);
    assert_eq!(section_zero.add.as_ref().unwrap().len(), 2048);
    assert_eq!(section_zero.add.as_ref().unwrap()[1], 0x21);

    let section_three = &exported.sections[1];
    assert_eq!(section_three.blocks[2047], 159);
    assert_eq!(section_three.data[1023], 0xf0);
    assert!(section_three.add.is_none());

    let document = export_document(&exported);
    let region_bytes = region_with_chunk(&document, CHUNK);
    let mut reloaded = store(1);
    let report = import_region_chunk(&region_bytes, CHUNK, &mut reloaded).unwrap();
    assert_eq!(report.section_count, 2);
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        reloaded.advance_lifecycle(report.handle, next).unwrap();
    }
    for (position, expected) in [
        (BlockPos::new(-32, 0, -16), state(1, 1)),
        (BlockPos::new(-31, 0, -16), state(2, 2)),
        (BlockPos::new(-30, 0, -16), state(300, 10)),
        (BlockPos::new(-29, 0, -16), state(512, 3)),
        (BlockPos::new(-17, 55, -1), state(159, 15)),
    ] {
        assert_eq!(reloaded.block(position), BlockQuery::Loaded(expected));
    }
}

#[test]
fn rejects_export_before_chunk_is_ready() {
    let mut chunks = store(1);
    let handle = chunks.request_chunk(CHUNK).unwrap();
    chunks.begin_chunk_load(handle).unwrap();
    assert_eq!(
        export_chunk_block_arrays(&chunks, handle),
        Err(ChunkExportError::ChunkNotReady),
    );
}
