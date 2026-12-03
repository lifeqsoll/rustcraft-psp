//! Read-only parser for the 4096-byte legacy Anvil region layout.

use core::convert::TryFrom;

use crate::CompressionKind;

pub const REGION_SECTOR_BYTES: usize = 4096;
pub const REGION_HEADER_BYTES: usize = 8192;
const REGION_INDEX_ENTRIES: usize = 1024;

/// Maximum region file size checked before parsing its sector table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegionLimits {
    pub max_file_bytes: usize,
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

fn location(bytes: &[u8], index: usize) -> (u32, u8) {
    let start = index * 4;
    let record = &bytes[start..start + 4];
    let offset = u32::from_be_bytes([0, record[0], record[1], record[2]]);
    (offset, record[3])
}
