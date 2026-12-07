//! Bounded parser and copy-on-write record planner for legacy Anvil regions.

use alloc::vec::Vec;
use core::convert::TryFrom;
use rustcraft_core::world::{ChunkPos, RegionChunkPos, RegionPos};

use crate::compression::compress_fast;
use crate::{
    CompressionError, CompressionKind, CompressionLimits, NamedTag, NbtError, NbtLimits, Tag,
    encode,
};

pub const REGION_SECTOR_BYTES: usize = 4096;
pub const REGION_HEADER_BYTES: usize = 8192;
const REGION_INDEX_ENTRIES: usize = 1024;

/// Maximum region file size checked before parsing its sector table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionLimits {
    pub max_file_bytes: usize,
}

/// One resident Anvil region file in the world streaming cache.
#[derive(Debug, Eq, PartialEq)]
pub struct CachedRegion {
    position: RegionPos,
    bytes: Vec<u8>,
}

impl CachedRegion {
    pub fn new(position: RegionPos, bytes: Vec<u8>) -> Self {
        Self { position, bytes }
    }

    pub const fn position(&self) -> RegionPos {
        self.position
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn bytes_mut(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Returns whether a resident region cache entry can serve a requested region.
///
/// Kept independent from storage I/O so platform adapters and host fixtures use
/// the same signed-region cache decision.
pub fn region_cache_hit(cached: Option<RegionPos>, requested: RegionPos) -> bool {
    cached == Some(requested)
}

/// Replaces the resident region entry and returns its previous contents, if any.
pub fn replace_region_cache(
    cache: &mut Option<CachedRegion>,
    position: RegionPos,
    bytes: Vec<u8>,
) -> Option<CachedRegion> {
    cache.replace(CachedRegion::new(position, bytes))
}

impl RegionLimits {
    pub const DEFAULT: Self = Self {
        max_file_bytes: 16 * 1024 * 1024,
    };
}

impl Default for RegionLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Combined input/output budgets for one chunk record write plan.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionWriteLimits {
    pub region: RegionLimits,
    pub nbt: NbtLimits,
    pub compression: CompressionLimits,
}

impl RegionWriteLimits {
    pub const DEFAULT: Self = Self {
        region: RegionLimits::DEFAULT,
        nbt: NbtLimits::DEFAULT,
        compression: CompressionLimits::DEFAULT,
    };
}

impl Default for RegionWriteLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Malformed or unsupported data in an Anvil region index or chunk record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegionError {
    FileTooLarge,
    InvalidFileSize,
    InvalidLocation,
    HeaderSectorReference,
    OverlappingSectors,
    CoordinateOutOfRange,
    InvalidChunkLength,
    UnsupportedCompression(u8),
    LengthOverflow,
}

/// Failure while preparing a legacy chunk record for a copy-on-write commit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegionWriteError {
    Region(RegionError),
    Nbt(NbtError),
    Compression(CompressionError),
    InvalidChunkSchema,
    ChunkOutsideRegion,
    CoordinateMismatch,
    SectorCountOverflow,
    SectorOffsetOverflow,
    AllocationFailed,
}

impl From<RegionError> for RegionWriteError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

impl From<NbtError> for RegionWriteError {
    fn from(error: NbtError) -> Self {
        Self::Nbt(error)
    }
}

impl From<CompressionError> for RegionWriteError {
    fn from(error: CompressionError) -> Self {
        Self::Compression(error)
    }
}

/// A validated view over the on-disk region bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionFile<'a> {
    bytes: &'a [u8],
    sectors: u32,
}

/// A borrowed compressed chunk record and its legacy save timestamp.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionChunk<'a> {
    pub timestamp: u32,
    pub compression: CompressionKind,
    pub compressed_data: &'a [u8],
}

/// Appended sectors and header entries for replacing one chunk record.
///
/// This is a preparation result only. A storage layer must write and flush
/// `append_sectors()` before publishing the location and timestamp entries.
/// It must add journaling or an equivalent recovery protocol before claiming
/// crash-safe saves. The previous allocation remains untouched and becomes an
/// orphan after a successful header update.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegionWritePlan {
    header_index: usize,
    sector_offset: u32,
    sector_count: u8,
    append_sectors: Vec<u8>,
    location_entry: [u8; 4],
    timestamp_entry: [u8; 4],
}

/// Opt-in timings for the bounded stages used to prepare one Anvil chunk write.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RegionWriteStageTimings {
    pub validation_us: u64,
    pub region_parse_us: u64,
    pub nbt_encode_us: u64,
    pub compression_us: u64,
    pub sector_plan_us: u64,
}

impl RegionWritePlan {
    pub const fn header_index(&self) -> usize {
        self.header_index
    }

    pub const fn sector_offset(&self) -> u32 {
        self.sector_offset
    }

    pub const fn sector_count(&self) -> u8 {
        self.sector_count
    }

    pub fn append_sectors(&self) -> &[u8] {
        &self.append_sectors
    }

    /// Heap bytes retained by the append buffer, excluding allocator metadata.
    pub fn memory_bytes(&self) -> usize {
        self.append_sectors.capacity()
    }

    pub const fn location_entry(&self) -> [u8; 4] {
        self.location_entry
    }

    pub const fn timestamp_entry(&self) -> [u8; 4] {
        self.timestamp_entry
    }
}

/// Prepare a zlib-compressed chunk replacement without changing `region_bytes`.
///
/// New records are appended after the currently allocated region sectors. The
/// returned location entry can be published only after the sector write has
/// been flushed by the caller. Repeated replacements consume additional region
/// sectors; a later transactional storage layer must compact or replace the
/// region safely before space is exhausted.
pub fn prepare_chunk_write(
    region_bytes: &[u8],
    region_position: RegionPos,
    chunk_position: ChunkPos,
    chunk_nbt: &NamedTag,
    timestamp: u32,
    limits: RegionWriteLimits,
) -> Result<RegionWritePlan, RegionWriteError> {
    prepare_chunk_write_inner::<false, _>(
        region_bytes,
        region_position,
        chunk_position,
        chunk_nbt,
        timestamp,
        limits,
        || 0,
    )
    .map(|(plan, _)| plan)
}

/// Prepare a chunk write plan while measuring its independent serialization
/// and region-planning stages with a caller-supplied monotonic microsecond clock.
///
/// This is intended for diagnostics and benchmarks. The ordinary
/// [`prepare_chunk_write`] path remains available without timer calls.
pub fn prepare_chunk_write_with_timing<F>(
    region_bytes: &[u8],
    region_position: RegionPos,
    chunk_position: ChunkPos,
    chunk_nbt: &NamedTag,
    timestamp: u32,
    limits: RegionWriteLimits,
    now_micros: F,
) -> Result<(RegionWritePlan, RegionWriteStageTimings), RegionWriteError>
where
    F: FnMut() -> u64,
{
    prepare_chunk_write_inner::<true, _>(
        region_bytes,
        region_position,
        chunk_position,
        chunk_nbt,
        timestamp,
        limits,
        now_micros,
    )
}

fn prepare_chunk_write_inner<const MEASURE: bool, F>(
    region_bytes: &[u8],
    region_position: RegionPos,
    chunk_position: ChunkPos,
    chunk_nbt: &NamedTag,
    timestamp: u32,
    limits: RegionWriteLimits,
    mut now_micros: F,
) -> Result<(RegionWritePlan, RegionWriteStageTimings), RegionWriteError>
where
    F: FnMut() -> u64,
{
    let mut stage_timings = RegionWriteStageTimings::default();
    let mut stage_started = stage_start::<MEASURE, _>(&mut now_micros);
    let (actual_region, local_position) = chunk_position.region_and_local();
    if actual_region != region_position {
        return Err(RegionWriteError::ChunkOutsideRegion);
    }

    let root = parse_chunk_coordinates(chunk_nbt)?;
    if root != chunk_position {
        return Err(RegionWriteError::CoordinateMismatch);
    }
    stage_timings.validation_us = stage_elapsed::<MEASURE, _>(&mut now_micros, stage_started);

    stage_started = stage_start::<MEASURE, _>(&mut now_micros);
    let region = RegionFile::parse(region_bytes, limits.region)?;
    stage_timings.region_parse_us = stage_elapsed::<MEASURE, _>(&mut now_micros, stage_started);

    stage_started = stage_start::<MEASURE, _>(&mut now_micros);
    let mut bounded_nbt_limits = limits.nbt;
    bounded_nbt_limits.max_output_bytes = bounded_nbt_limits
        .max_output_bytes
        .min(limits.compression.max_input_bytes);
    let nbt_bytes = encode(chunk_nbt, bounded_nbt_limits)?;
    stage_timings.nbt_encode_us = stage_elapsed::<MEASURE, _>(&mut now_micros, stage_started);

    stage_started = stage_start::<MEASURE, _>(&mut now_micros);
    let compressed = compress_fast(&nbt_bytes, CompressionKind::Zlib, limits.compression)?;
    drop(nbt_bytes);
    stage_timings.compression_us = stage_elapsed::<MEASURE, _>(&mut now_micros, stage_started);

    stage_started = stage_start::<MEASURE, _>(&mut now_micros);
    let length = compressed
        .len()
        .checked_add(1)
        .ok_or(RegionWriteError::SectorCountOverflow)?;
    let length_u32 = u32::try_from(length).map_err(|_| RegionWriteError::SectorCountOverflow)?;
    let record_bytes = length
        .checked_add(4)
        .ok_or(RegionWriteError::SectorCountOverflow)?;
    let sectors = record_bytes
        .checked_add(REGION_SECTOR_BYTES - 1)
        .ok_or(RegionWriteError::SectorCountOverflow)?
        / REGION_SECTOR_BYTES;
    let sector_count = u8::try_from(sectors).map_err(|_| RegionWriteError::SectorCountOverflow)?;
    if sectors == 0 {
        return Err(RegionWriteError::SectorCountOverflow);
    }

    let sector_offset = region.sector_count();
    if sector_offset > 0x00ff_ffff {
        return Err(RegionWriteError::SectorOffsetOverflow);
    }
    let end_sector = sector_offset
        .checked_add(u32::from(sector_count))
        .ok_or(RegionWriteError::SectorOffsetOverflow)?;
    let end_bytes = usize::try_from(end_sector)
        .ok()
        .and_then(|count| count.checked_mul(REGION_SECTOR_BYTES))
        .ok_or(RegionWriteError::SectorOffsetOverflow)?;
    if end_bytes > limits.region.max_file_bytes {
        return Err(RegionWriteError::Region(RegionError::FileTooLarge));
    }

    let append_len = sectors
        .checked_mul(REGION_SECTOR_BYTES)
        .ok_or(RegionWriteError::SectorCountOverflow)?;
    let mut append_sectors = Vec::new();
    append_sectors
        .try_reserve_exact(append_len)
        .map_err(|_| RegionWriteError::AllocationFailed)?;
    append_sectors.resize(append_len, 0);
    append_sectors[..4].copy_from_slice(&length_u32.to_be_bytes());
    append_sectors[4] = CompressionKind::Zlib as u8;
    append_sectors[5..5 + compressed.len()].copy_from_slice(&compressed);

    let offset_bytes = sector_offset.to_be_bytes();
    let location_entry = [
        offset_bytes[1],
        offset_bytes[2],
        offset_bytes[3],
        sector_count,
    ];
    let local = RegionChunkPos::new(local_position.x(), local_position.z())
        .map_err(|_| RegionWriteError::ChunkOutsideRegion)?;
    let plan = RegionWritePlan {
        header_index: local.region_index(),
        sector_offset,
        sector_count,
        append_sectors,
        location_entry,
        timestamp_entry: timestamp.to_be_bytes(),
    };
    stage_timings.sector_plan_us = stage_elapsed::<MEASURE, _>(&mut now_micros, stage_started);
    Ok((plan, stage_timings))
}

#[inline(always)]
fn stage_start<const MEASURE: bool, F: FnMut() -> u64>(now_micros: &mut F) -> u64 {
    if MEASURE { now_micros() } else { 0 }
}

#[inline(always)]
fn stage_elapsed<const MEASURE: bool, F: FnMut() -> u64>(now_micros: &mut F, started: u64) -> u64 {
    if MEASURE {
        now_micros().saturating_sub(started)
    } else {
        0
    }
}

fn parse_chunk_coordinates(root: &NamedTag) -> Result<ChunkPos, RegionWriteError> {
    let Tag::Compound(root_fields) = &root.payload else {
        return Err(RegionWriteError::InvalidChunkSchema);
    };
    let level = unique_named_payload(
        root_fields,
        &[
            b'L' as u16,
            b'e' as u16,
            b'v' as u16,
            b'e' as u16,
            b'l' as u16,
        ],
    )?
    .ok_or(RegionWriteError::InvalidChunkSchema)?;
    let Tag::Compound(level_fields) = level else {
        return Err(RegionWriteError::InvalidChunkSchema);
    };
    let x = match unique_named_payload(
        level_fields,
        &[b'x' as u16, b'P' as u16, b'o' as u16, b's' as u16],
    )? {
        Some(Tag::Int(value)) => *value,
        _ => return Err(RegionWriteError::InvalidChunkSchema),
    };
    let z = match unique_named_payload(
        level_fields,
        &[b'z' as u16, b'P' as u16, b'o' as u16, b's' as u16],
    )? {
        Some(Tag::Int(value)) => *value,
        _ => return Err(RegionWriteError::InvalidChunkSchema),
    };
    Ok(ChunkPos::new(x, z))
}

fn unique_named_payload<'a>(
    fields: &'a [crate::NamedTag],
    name: &[u16],
) -> Result<Option<&'a Tag>, RegionWriteError> {
    let mut found = None;
    for field in fields {
        if field.name.as_utf16() == name {
            if found.is_some() {
                return Err(RegionWriteError::InvalidChunkSchema);
            }
            found = Some(&field.payload);
        }
    }
    Ok(found)
}

impl<'a> RegionFile<'a> {
    /// Validate the 8 KiB header, file alignment, and all allocated sectors.
    pub fn parse(bytes: &'a [u8], limits: RegionLimits) -> Result<Self, RegionError> {
        if bytes.len() > limits.max_file_bytes {
            return Err(RegionError::FileTooLarge);
        }
        if bytes.len() < REGION_HEADER_BYTES || bytes.len() & (REGION_SECTOR_BYTES - 1) != 0 {
            return Err(RegionError::InvalidFileSize);
        }
        let sectors = u32::try_from(bytes.len() / REGION_SECTOR_BYTES)
            .map_err(|_| RegionError::LengthOverflow)?;

        for index in 0..REGION_INDEX_ENTRIES {
            let (offset, count) = location(bytes, index);
            if offset == 0 && count == 0 {
                continue;
            }
            if offset == 0 || count == 0 {
                return Err(RegionError::InvalidLocation);
            }
            if offset < 2 {
                return Err(RegionError::HeaderSectorReference);
            }
            let end = offset
                .checked_add(u32::from(count))
                .ok_or(RegionError::LengthOverflow)?;
            if end > sectors {
                return Err(RegionError::HeaderSectorReference);
            }
            for previous in 0..index {
                let (previous_offset, previous_count) = location(bytes, previous);
                if previous_offset == 0 || previous_count == 0 {
                    continue;
                }
                let previous_end = previous_offset
                    .checked_add(u32::from(previous_count))
                    .ok_or(RegionError::LengthOverflow)?;
                if offset < previous_end && previous_offset < end {
                    return Err(RegionError::OverlappingSectors);
                }
            }
        }

        Ok(Self { bytes, sectors })
    }

    pub const fn sector_count(&self) -> u32 {
        self.sectors
    }

    /// Whether unreferenced or oversized record sectors now cost at least as
    /// much space as the live records. The two header sectors are included in
    /// the live baseline; a small fixed slack avoids rewriting tiny regions.
    pub fn should_compact(&self) -> Result<bool, RegionError> {
        let mut live_sectors = 2_u32;
        for local_z in 0..32 {
            for local_x in 0..32 {
                let Some(chunk) = self.chunk(local_x, local_z)? else {
                    continue;
                };
                let record_bytes = chunk
                    .compressed_data
                    .len()
                    .checked_add(5)
                    .ok_or(RegionError::LengthOverflow)?;
                let sectors = record_bytes
                    .checked_add(REGION_SECTOR_BYTES - 1)
                    .ok_or(RegionError::LengthOverflow)?
                    / REGION_SECTOR_BYTES;
                live_sectors = live_sectors
                    .checked_add(u32::try_from(sectors).map_err(|_| RegionError::LengthOverflow)?)
                    .ok_or(RegionError::LengthOverflow)?;
            }
        }
        let orphaned_sectors = self.sectors.saturating_sub(live_sectors);
        Ok(orphaned_sectors >= 8 && orphaned_sectors >= live_sectors)
    }

    /// Get a chunk at local region coordinates. Its payload borrows the input
    /// region buffer and excludes both the length and compression bytes.
    pub fn chunk(&self, local_x: u8, local_z: u8) -> Result<Option<RegionChunk<'a>>, RegionError> {
        if local_x >= 32 || local_z >= 32 {
            return Err(RegionError::CoordinateOutOfRange);
        }
        let index = usize::from(local_x) + usize::from(local_z) * 32;
        let (sector_offset, sector_count) = location(self.bytes, index);
        if sector_offset == 0 {
            return Ok(None);
        }

        let sector_start = usize::try_from(sector_offset)
            .map_err(|_| RegionError::LengthOverflow)?
            .checked_mul(REGION_SECTOR_BYTES)
            .ok_or(RegionError::LengthOverflow)?;
        let allocated_len = usize::from(sector_count)
            .checked_mul(REGION_SECTOR_BYTES)
            .ok_or(RegionError::LengthOverflow)?;
        let length_bytes = self
            .bytes
            .get(sector_start..sector_start + 4)
            .ok_or(RegionError::InvalidChunkLength)?;
        let length = u32::from_be_bytes([
            length_bytes[0],
            length_bytes[1],
            length_bytes[2],
            length_bytes[3],
        ]);
        if length == 0 || u64::from(length) > (allocated_len - 4) as u64 {
            return Err(RegionError::InvalidChunkLength);
        }
        let record_end = sector_start
            .checked_add(4)
            .and_then(|start| start.checked_add(length as usize))
            .ok_or(RegionError::LengthOverflow)?;
        let record = self
            .bytes
            .get(sector_start + 4..record_end)
            .ok_or(RegionError::InvalidChunkLength)?;
        let compression_id = *record.first().ok_or(RegionError::InvalidChunkLength)?;
        let compression = CompressionKind::try_from(compression_id)
            .map_err(|_| RegionError::UnsupportedCompression(compression_id))?;
        let timestamp_start = REGION_SECTOR_BYTES + index * 4;
        let timestamp_bytes = &self.bytes[timestamp_start..timestamp_start + 4];
        let timestamp = u32::from_be_bytes([
            timestamp_bytes[0],
            timestamp_bytes[1],
            timestamp_bytes[2],
            timestamp_bytes[3],
        ]);

        Ok(Some(RegionChunk {
            timestamp,
            compression,
            compressed_data: &record[1..],
        }))
    }
}

pub(crate) fn location(bytes: &[u8], index: usize) -> (u32, u8) {
    let start = index * 4;
    let record = &bytes[start..start + 4];
    let offset = u32::from_be_bytes([0, record[0], record[1], record[2]]);
    (offset, record[3])
}
