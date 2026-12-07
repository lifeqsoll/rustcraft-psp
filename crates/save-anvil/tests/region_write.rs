extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;
use rustcraft_core::world::{ChunkPos, RegionPos};
use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, NamedTag, NbtError, NbtLimits, NbtString, RegionError,
    RegionFile, RegionLimits, RegionWriteError, RegionWriteLimits, Tag, decode, decompress,
    prepare_chunk_write, prepare_chunk_write_with_timing,
};

const SECTOR_BYTES: usize = 4096;
const HEADER_BYTES: usize = SECTOR_BYTES * 2;
const JAVA_ZLIB: &[u8] = &[0x78, 0x9c, 0xe3, 0x62, 0x60, 0x60, 0, 0, 0, 0x2c, 0, 0x0b];

fn chunk_nbt(x: i32, z: i32) -> NamedTag {
    NamedTag::new(
        NbtString::default(),
        Tag::Compound(vec![NamedTag::new(
            NbtString::from_utf8("Level"),
            Tag::Compound(vec![
                NamedTag::new(NbtString::from_utf8("xPos"), Tag::Int(x)),
                NamedTag::new(NbtString::from_utf8("zPos"), Tag::Int(z)),
            ]),
        )]),
    )
}

fn chunk_nbt_with_payload(x: i32, z: i32, payload: Vec<u8>) -> NamedTag {
    let mut level = match chunk_nbt(x, z).payload {
        Tag::Compound(mut root) => match root.remove(0).payload {
            Tag::Compound(fields) => fields,
            _ => unreachable!(),
        },
        _ => unreachable!(),
    };
    level.push(NamedTag::new(
        NbtString::from_utf8("testPayload"),
        Tag::ByteArray(payload),
    ));
    NamedTag::new(
        NbtString::default(),
        Tag::Compound(vec![NamedTag::new(
            NbtString::from_utf8("Level"),
            Tag::Compound(level),
        )]),
    )
}

fn set_chunk_record(bytes: &mut [u8], x: u8, z: u8, sector: u32, timestamp: u32) {
    let index = usize::from(x) + usize::from(z) * 32;
    let location = index * 4;
    bytes[location..location + 4].copy_from_slice(&[
        (sector >> 16) as u8,
        (sector >> 8) as u8,
        sector as u8,
        1,
    ]);
    let timestamp_offset = SECTOR_BYTES + location;
    bytes[timestamp_offset..timestamp_offset + 4].copy_from_slice(&timestamp.to_be_bytes());
    let record = sector as usize * SECTOR_BYTES;
    bytes[record..record + 4].copy_from_slice(&((JAVA_ZLIB.len() + 1) as u32).to_be_bytes());
    bytes[record + 4] = CompressionKind::Zlib as u8;
    bytes[record + 5..record + 5 + JAVA_ZLIB.len()].copy_from_slice(JAVA_ZLIB);
}

fn region_with_two_chunks() -> Vec<u8> {
    let mut bytes = vec![0; HEADER_BYTES + 2 * SECTOR_BYTES];
    set_chunk_record(&mut bytes, 31, 31, 2, 100);
    set_chunk_record(&mut bytes, 30, 31, 3, 200);
    bytes
}

fn commit_plan_to_test_copy(
    mut bytes: Vec<u8>,
    plan: &rustcraft_save_anvil::RegionWritePlan,
) -> Vec<u8> {
    bytes.extend_from_slice(plan.append_sectors());
    let index = plan.header_index();
    let entry = index * 4;
    bytes[entry..entry + 4].copy_from_slice(&plan.location_entry());
    let timestamp = SECTOR_BYTES + entry;
    bytes[timestamp..timestamp + 4].copy_from_slice(&plan.timestamp_entry());
    bytes
}

#[test]
fn prepares_copy_on_write_record_and_preserves_negative_coordinate_neighbor() {
    let original = region_with_two_chunks();
    let original_copy = original.clone();
    let region_pos = RegionPos::new(-2, -1);
    let target = ChunkPos::new(-33, -1); // local (31,31), replacing an existing record
    let neighbor = ChunkPos::new(-34, -1); // local (30,31)
    let replacement = chunk_nbt(target.x, target.z);

    let plan = prepare_chunk_write(
        &original,
        region_pos,
        target,
        &replacement,
        777,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();

    assert_eq!(
        original, original_copy,
        "preparing a plan must not mutate input"
    );
    assert_eq!(plan.sector_offset(), 4);
    assert_eq!(plan.header_index(), 31 + 31 * 32);
    assert_eq!(plan.timestamp_entry(), 777u32.to_be_bytes());
    assert_eq!(plan.location_entry(), [0, 0, 4, plan.sector_count()]);
    assert_eq!(
        plan.append_sectors().len(),
        usize::from(plan.sector_count()) * SECTOR_BYTES
    );

    let updated = commit_plan_to_test_copy(original, &plan);
    let parsed = RegionFile::parse(&updated, RegionLimits::DEFAULT).unwrap();
    let written = parsed.chunk(31, 31).unwrap().unwrap();
    assert_eq!(written.timestamp, 777);
    assert_eq!(written.compression, CompressionKind::Zlib);
    let nbt_bytes = decompress(
        written.compressed_data,
        written.compression,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    assert_eq!(decode(&nbt_bytes, NbtLimits::DEFAULT).unwrap(), replacement);

    let untouched = parsed.chunk(30, 31).unwrap().unwrap();
    assert_eq!(untouched.timestamp, 200);
    assert_eq!(untouched.compressed_data, JAVA_ZLIB);
    let neighbor_chunk = ChunkPos::from_region_local(
        region_pos,
        rustcraft_core::world::RegionChunkPos::new(30, 31).unwrap(),
    )
    .unwrap();
    assert_eq!(neighbor_chunk, neighbor);
}

#[test]
fn measured_chunk_write_preserves_the_plan_and_reports_individual_stages() {
    let region = region_with_two_chunks();
    let region_pos = RegionPos::new(-2, -1);
    let target = ChunkPos::new(-33, -1);
    let replacement = chunk_nbt(target.x, target.z);
    let expected = prepare_chunk_write(
        &region,
        region_pos,
        target,
        &replacement,
        777,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();

    let mut clock = 0_u64;
    let (measured, stages) = prepare_chunk_write_with_timing(
        &region,
        region_pos,
        target,
        &replacement,
        777,
        RegionWriteLimits::DEFAULT,
        || {
            clock += 100;
            clock
        },
    )
    .unwrap();

    assert_eq!(measured, expected);
    assert_eq!(stages.validation_us, 100);
    assert_eq!(stages.region_parse_us, 100);
    assert_eq!(stages.nbt_encode_us, 100);
    assert_eq!(stages.compression_us, 100);
    assert_eq!(stages.sector_plan_us, 100);
    assert_eq!(clock, 1_000);
}

#[test]
fn rejects_wrong_region_and_mismatched_chunk_nbt_coordinates() {
    let original = region_with_two_chunks();
    let target = ChunkPos::new(-33, -1);
    let document = chunk_nbt(target.x, target.z);

    assert_eq!(
        prepare_chunk_write(
            &original,
            RegionPos::new(-1, -1),
            target,
            &document,
            1,
            RegionWriteLimits::DEFAULT,
        ),
        Err(RegionWriteError::ChunkOutsideRegion),
    );
    assert_eq!(
        prepare_chunk_write(
            &original,
            RegionPos::new(-2, -1),
            target,
            &chunk_nbt(0, 0),
            1,
            RegionWriteLimits::DEFAULT,
        ),
        Err(RegionWriteError::CoordinateMismatch),
    );
}

#[test]
fn rejects_bad_schema_and_capacity_before_returning_a_plan() {
    let original = region_with_two_chunks();
    let target = ChunkPos::new(-33, -1);
    let region_pos = RegionPos::new(-2, -1);
    let bad_document = NamedTag::new(NbtString::default(), Tag::Int(42));
    assert_eq!(
        prepare_chunk_write(
            &original,
            region_pos,
            target,
            &bad_document,
            1,
            RegionWriteLimits::DEFAULT,
        ),
        Err(RegionWriteError::InvalidChunkSchema),
    );

    let cap_at_existing_size = RegionWriteLimits {
        region: RegionLimits {
            max_file_bytes: original.len(),
        },
        ..RegionWriteLimits::DEFAULT
    };
    assert_eq!(
        prepare_chunk_write(
            &original,
            region_pos,
            target,
            &chunk_nbt(target.x, target.z),
            1,
            cap_at_existing_size,
        ),
        Err(RegionWriteError::Region(RegionError::FileTooLarge)),
    );

    let mut tiny_nbt_budget = NbtLimits::DEFAULT;
    tiny_nbt_budget.max_nodes = 0;
    let tiny_limits = RegionWriteLimits {
        nbt: tiny_nbt_budget,
        ..RegionWriteLimits::DEFAULT
    };
    assert_eq!(
        prepare_chunk_write(
            &original,
            region_pos,
            target,
            &chunk_nbt(target.x, target.z),
            1,
            tiny_limits,
        ),
        Err(RegionWriteError::Nbt(NbtError::NodeLimitExceeded)),
    );

    let input_limited = RegionWriteLimits {
        compression: CompressionLimits {
            max_input_bytes: 1,
            ..CompressionLimits::DEFAULT
        },
        ..RegionWriteLimits::DEFAULT
    };
    assert_eq!(
        prepare_chunk_write(
            &original,
            region_pos,
            target,
            &chunk_nbt(target.x, target.z),
            1,
            input_limited,
        ),
        Err(RegionWriteError::Nbt(NbtError::OutputTooLarge)),
    );
}

#[test]
fn rejects_record_that_cannot_fit_the_one_byte_sector_count() {
    let original = region_with_two_chunks();
    let target = ChunkPos::new(-33, -1);
    let mut state = 0x6d2b_79f5u32;
    let payload = (0..1_048_576)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect::<Vec<_>>();
    let oversized = chunk_nbt_with_payload(target.x, target.z, payload);
    let compression_limits = CompressionLimits {
        max_input_bytes: 2 * 1024 * 1024,
        max_output_bytes: 2 * 1024 * 1024,
    };
    let write_limits = RegionWriteLimits {
        region: RegionLimits {
            max_file_bytes: 4 * 1024 * 1024,
        },
        compression: compression_limits,
        ..RegionWriteLimits::DEFAULT
    };

    assert_eq!(
        prepare_chunk_write(
            &original,
            RegionPos::new(-2, -1),
            target,
            &oversized,
            1,
            write_limits,
        ),
        Err(RegionWriteError::SectorCountOverflow),
    );
}
