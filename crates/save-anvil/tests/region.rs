use alloc::vec;
use alloc::vec::Vec;
use rustcraft_save_anvil::{CompressionKind, RegionError, RegionFile, RegionLimits};

extern crate alloc;

const JAVA_ZLIB: &[u8] = &[0x78, 0x9c, 0xe3, 0x62, 0x60, 0x60, 0, 0, 0, 0x2c, 0, 0x0b];

fn region_fixture() -> Vec<u8> {
    let mut bytes = vec![0; 3 * 4096];
    bytes[0..4].copy_from_slice(&[0, 0, 2, 1]); // chunk 0 -> sector 2, one sector
    bytes[4096..4100].copy_from_slice(&1234u32.to_be_bytes());
    let start = 2 * 4096;
    bytes[start..start + 4].copy_from_slice(&((JAVA_ZLIB.len() + 1) as u32).to_be_bytes());
    bytes[start + 4] = 2;
    bytes[start + 5..start + 5 + JAVA_ZLIB.len()].copy_from_slice(JAVA_ZLIB);
    bytes
}

#[test]
fn reads_location_timestamp_length_and_compression_without_copying_chunk_payload() {
    let bytes = region_fixture();
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(region.sector_count(), 3);
    assert!(region.chunk(1, 0).unwrap().is_none());
    let chunk = region.chunk(0, 0).unwrap().unwrap();
    assert_eq!(chunk.timestamp, 1234);
    assert_eq!(chunk.compression, CompressionKind::Zlib);
    assert_eq!(chunk.compressed_data, JAVA_ZLIB);
}

#[test]
fn detects_region_sector_slack_before_it_matches_live_record_space() {
    let compact = region_fixture();
    let region = RegionFile::parse(&compact, RegionLimits::DEFAULT).unwrap();
    assert!(!region.should_compact().unwrap());

    let mut with_orphans = compact;
    with_orphans.resize(11 * 4096, 0);
    let region = RegionFile::parse(&with_orphans, RegionLimits::DEFAULT).unwrap();
    assert!(region.should_compact().unwrap());
}

#[test]
fn rejects_malformed_file_sizes_locations_and_overlapping_sectors() {
    assert_eq!(
        RegionFile::parse(&[0; 8191], RegionLimits::DEFAULT),
        Err(RegionError::InvalidFileSize)
    );
    let mut unaligned = vec![0; 8193];
    assert_eq!(
        RegionFile::parse(&unaligned, RegionLimits::DEFAULT),
        Err(RegionError::InvalidFileSize)
    );
    unaligned.resize(8192, 0);
    unaligned[0..4].copy_from_slice(&[0, 0, 1, 1]);
    assert_eq!(
        RegionFile::parse(&unaligned, RegionLimits::DEFAULT),
        Err(RegionError::HeaderSectorReference)
    );

    let mut out_of_bounds = region_fixture();
    out_of_bounds[0..4].copy_from_slice(&[0, 0, 3, 1]);
    assert_eq!(
        RegionFile::parse(&out_of_bounds, RegionLimits::DEFAULT),
        Err(RegionError::HeaderSectorReference)
    );

    let mut partial_empty = region_fixture();
    partial_empty[0..4].copy_from_slice(&[0, 0, 0, 1]);
    assert_eq!(
        RegionFile::parse(&partial_empty, RegionLimits::DEFAULT),
        Err(RegionError::InvalidLocation)
    );

    let mut overlap = region_fixture();
    overlap[4..8].copy_from_slice(&[0, 0, 2, 1]);
    assert_eq!(
        RegionFile::parse(&overlap, RegionLimits::DEFAULT),
        Err(RegionError::OverlappingSectors)
    );
}

#[test]
fn rejects_invalid_chunk_record_length_compression_and_coordinates() {
    let mut bytes = region_fixture();
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(region.chunk(32, 0), Err(RegionError::CoordinateOutOfRange));

    let start = 2 * 4096;
    bytes[start..start + 4].copy_from_slice(&0u32.to_be_bytes());
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(region.chunk(0, 0), Err(RegionError::InvalidChunkLength));

    bytes[start..start + 4].copy_from_slice(&((JAVA_ZLIB.len() + 1) as u32).to_be_bytes());
    bytes[start + 4] = 3;
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(
        region.chunk(0, 0),
        Err(RegionError::UnsupportedCompression(3))
    );

    bytes[start + 4] = 2;
    bytes[start..start + 4].copy_from_slice(&4093u32.to_be_bytes());
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(region.chunk(0, 0), Err(RegionError::InvalidChunkLength));
}

#[test]
fn enforces_region_size_and_header_index_bounds() {
    let bytes = region_fixture();
    assert_eq!(
        RegionFile::parse(
            &bytes,
            RegionLimits {
                max_file_bytes: 8192
            }
        ),
        Err(RegionError::FileTooLarge)
    );
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    assert_eq!(region.chunk(0, 32), Err(RegionError::CoordinateOutOfRange));
}
