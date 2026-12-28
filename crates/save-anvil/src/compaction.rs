//! Bounded Anvil region compaction with a same-directory recovery swap.

use rustcraft_platform_api::{
    DirectoryEntry, OpenOptions, PlatformError, SeekFrom, Storage, read_exact, write_all,
};

use crate::region::{REGION_HEADER_BYTES, REGION_SECTOR_BYTES, RegionFile, location};
use crate::{CompressionKind, RegionError, RegionLimits};

const REGION_INDEX_ENTRIES: usize = 1024;

/// Failure while compacting or recovering one legacy Anvil region file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompactionError {
    Storage(PlatformError),
    Region(RegionError),
    InvalidPaths,
    ActiveCompaction,
    InvalidSidecars,
    ConcurrentModification,
    RegionTooLarge,
}

impl From<PlatformError> for CompactionError {
    fn from(error: PlatformError) -> Self {
        Self::Storage(error)
    }
}

impl From<RegionError> for CompactionError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

/// Rewrite a region with only its referenced records, then publish it through
/// a same-directory backup swap.
///
/// `region_snapshot` must be the exact current file contents. The function
/// validates that snapshot, streams a compact image to `temp_path`, validates
/// the image, and compares the source file with the snapshot again immediately
/// before swapping. Only fixed 4 KiB buffers plus the two 4 KiB header tables
/// are used for output; there is no second region-sized allocation. Live chunk
/// compression bytes and timestamps are preserved. The three paths must also
/// differ on FAT, where ASCII case is ignored. Callers must serialize all
/// operations on this region and resolve any active chunk-write journal first.
///
/// On error, call [`recover_region_compaction`] before using this region. An
/// error after the backup is removed may be reported even though the already
/// synced compacted region is in place; in that case recovery is idempotent.
pub fn compact_region<S: Storage>(
    storage: &mut S,
    region_path: &str,
    temp_path: &str,
    backup_path: &str,
    region_snapshot: &[u8],
    limits: RegionLimits,
) -> Result<(), CompactionError> {
    validate_paths(region_path, temp_path, backup_path)?;
    let source = RegionFile::parse(region_snapshot, limits)?;
    validate_snapshot_records(&source)?;
    if path_exists(storage, temp_path)? || path_exists(storage, backup_path)? {
        return Err(CompactionError::ActiveCompaction);
    }
    if !file_matches_snapshot(storage, region_path, region_snapshot)? {
        return Err(CompactionError::ConcurrentModification);
    }

    let expected_len = write_compacted_region(storage, temp_path, &source, limits)?;
    let actual_len = validate_region_path(storage, temp_path, limits)?;
    if actual_len != expected_len {
        return Err(CompactionError::Region(RegionError::InvalidFileSize));
    }
    if !file_matches_snapshot(storage, region_path, region_snapshot)? {
        return Err(CompactionError::ConcurrentModification);
    }

    storage.rename(region_path, backup_path)?;
    sync_path(storage, backup_path)?;
    storage.rename(temp_path, region_path)?;
    sync_path(storage, region_path)?;
    storage.remove_file(backup_path)?;
    sync_path(storage, region_path)?;
    Ok(())
}

/// Recover the deterministic temporary/backup swap used by
/// [`compact_region`]. Ambiguous combinations are left untouched.
pub fn recover_region_compaction<S: Storage>(
    storage: &mut S,
    region_path: &str,
    temp_path: &str,
    backup_path: &str,
    limits: RegionLimits,
) -> Result<(), CompactionError> {
    validate_paths(region_path, temp_path, backup_path)?;
    let has_region = path_exists(storage, region_path)?;
    let has_temp = path_exists(storage, temp_path)?;
    let has_backup = path_exists(storage, backup_path)?;

    match (has_region, has_temp, has_backup) {
        (false, false, false) => Ok(()),
        (true, false, false) => {
            validate_region_path(storage, region_path, limits)?;
            Ok(())
        }
        // The old region is still published; an incomplete or not-yet-swapped
        // temporary image can be discarded safely.
        (true, true, false) => {
            validate_region_path(storage, region_path, limits)?;
            storage.remove_file(temp_path)?;
            sync_path(storage, region_path)
        }
        // The new image was published and the old one remains as backup.
        (true, false, true) => {
            validate_region_path(storage, region_path, limits)?;
            storage.remove_file(backup_path)?;
            sync_path(storage, region_path)
        }
        // The first rename completed but publication did not. Restore the old
        // region before discarding any temporary output.
        (false, true, true) | (false, false, true) => {
            validate_region_path(storage, backup_path, limits)?;
            storage.rename(backup_path, region_path)?;
            sync_path(storage, region_path)?;
            if has_temp {
                storage.remove_file(temp_path)?;
                sync_path(storage, region_path)?;
            }
            Ok(())
        }
        // Both candidate regions and/or the temp image exist in a state that
        // the swap protocol cannot produce. Do not delete any candidate.
        (false, true, false) | (true, true, true) => Err(CompactionError::InvalidSidecars),
    }
}

fn validate_snapshot_records(region: &RegionFile<'_>) -> Result<(), CompactionError> {
    for index in 0..REGION_INDEX_ENTRIES {
        let x = (index % 32) as u8;
        let z = (index / 32) as u8;
        region.chunk(x, z)?;
    }
    Ok(())
}

fn write_compacted_region<S: Storage>(
    storage: &mut S,
    path: &str,
    region: &RegionFile<'_>,
    limits: RegionLimits,
) -> Result<usize, CompactionError> {
    let file = storage.open(
        path,
        OpenOptions {
            read: false,
            write: true,
            create: true,
            truncate: true,
            append: false,
        },
    )?;
    let result = (|| {
        let mut locations = [0_u8; REGION_SECTOR_BYTES];
        let mut timestamps = [0_u8; REGION_SECTOR_BYTES];
        let zeros = [0_u8; REGION_SECTOR_BYTES];
        write_all(storage, file, &zeros)?;
        write_all(storage, file, &zeros)?;
        let mut next_sector = 2_u32;

        for index in 0..REGION_INDEX_ENTRIES {
            let x = (index % 32) as u8;
            let z = (index / 32) as u8;
            let Some(chunk) = region.chunk(x, z)? else {
                continue;
            };
            let record_len = chunk
                .compressed_data
                .len()
                .checked_add(1)
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
            let record_len_u32 = u32::try_from(record_len)
                .map_err(|_| CompactionError::Region(RegionError::LengthOverflow))?;
            let allocated_bytes = record_len
                .checked_add(4)
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
            let sector_count = allocated_bytes
                .checked_add(REGION_SECTOR_BYTES - 1)
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?
                / REGION_SECTOR_BYTES;
            let sector_count_u8 = u8::try_from(sector_count)
                .ok()
                .filter(|count| *count > 0)
                .ok_or(CompactionError::Region(RegionError::InvalidChunkLength))?;
            if next_sector > 0x00ff_ffff {
                return Err(CompactionError::RegionTooLarge);
            }
            let end_sector = next_sector
                .checked_add(u32::from(sector_count_u8))
                .ok_or(CompactionError::RegionTooLarge)?;
            let end_bytes = usize::try_from(end_sector)
                .ok()
                .and_then(|sectors| sectors.checked_mul(REGION_SECTOR_BYTES))
                .ok_or(CompactionError::RegionTooLarge)?;
            if end_bytes > limits.max_file_bytes {
                return Err(CompactionError::RegionTooLarge);
            }

            let offset = next_sector.to_be_bytes();
            let entry = index * 4;
            locations[entry..entry + 4].copy_from_slice(&[
                offset[1],
                offset[2],
                offset[3],
                sector_count_u8,
            ]);
            timestamps[entry..entry + 4].copy_from_slice(&chunk.timestamp.to_be_bytes());

            write_all(storage, file, &record_len_u32.to_be_bytes())?;
            write_all(storage, file, &[chunk.compression as u8])?;
            write_all(storage, file, chunk.compressed_data)?;
            let padding = sector_count * REGION_SECTOR_BYTES - allocated_bytes;
            write_zero_padding(storage, file, padding, &zeros)?;
            next_sector = end_sector;
        }

        storage.seek(file, 0, SeekFrom::Start)?;
        write_all(storage, file, &locations)?;
        storage.seek(file, REGION_SECTOR_BYTES as i64, SeekFrom::Start)?;
        write_all(storage, file, &timestamps)?;
        storage.flush(file)?;
        usize::try_from(next_sector)
            .ok()
            .and_then(|sectors| sectors.checked_mul(REGION_SECTOR_BYTES))
            .ok_or(CompactionError::RegionTooLarge)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(CompactionError::Storage(error)),
        (Ok(length), Ok(())) => Ok(length),
    }
}

fn write_zero_padding<S: Storage>(
    storage: &mut S,
    file: S::File,
    mut bytes_left: usize,
    zeros: &[u8; REGION_SECTOR_BYTES],
) -> Result<(), CompactionError> {
    while bytes_left > 0 {
        let count = bytes_left.min(zeros.len());
        write_all(storage, file, &zeros[..count])?;
        bytes_left -= count;
    }
    Ok(())
}

fn validate_region_path<S: Storage>(
    storage: &mut S,
    path: &str,
    limits: RegionLimits,
) -> Result<usize, CompactionError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = (|| {
        let length = usize::try_from(storage.seek(file, 0, SeekFrom::End)?)
            .map_err(|_| CompactionError::Region(RegionError::LengthOverflow))?;
        if length > limits.max_file_bytes {
            return Err(CompactionError::Region(RegionError::FileTooLarge));
        }
        if length < REGION_HEADER_BYTES || !length.is_multiple_of(REGION_SECTOR_BYTES) {
            return Err(CompactionError::Region(RegionError::InvalidFileSize));
        }
        let sectors = u32::try_from(length / REGION_SECTOR_BYTES)
            .map_err(|_| CompactionError::Region(RegionError::LengthOverflow))?;
        let mut locations = [0_u8; REGION_SECTOR_BYTES];
        storage.seek(file, 0, SeekFrom::Start)?;
        read_exact(storage, file, &mut locations)?;
        let mut timestamps = [0_u8; REGION_SECTOR_BYTES];
        storage.seek(file, REGION_SECTOR_BYTES as i64, SeekFrom::Start)?;
        read_exact(storage, file, &mut timestamps)?;

        for index in 0..REGION_INDEX_ENTRIES {
            let (offset, count) = location(&locations, index);
            if offset == 0 && count == 0 {
                continue;
            }
            if offset == 0 || count == 0 {
                return Err(CompactionError::Region(RegionError::InvalidLocation));
            }
            if offset < 2 {
                return Err(CompactionError::Region(RegionError::HeaderSectorReference));
            }
            let end = offset
                .checked_add(u32::from(count))
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
            if end > sectors {
                return Err(CompactionError::Region(RegionError::HeaderSectorReference));
            }
            for previous in 0..index {
                let (previous_offset, previous_count) = location(&locations, previous);
                if previous_offset == 0 || previous_count == 0 {
                    continue;
                }
                let previous_end = previous_offset
                    .checked_add(u32::from(previous_count))
                    .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
                if offset < previous_end && previous_offset < end {
                    return Err(CompactionError::Region(RegionError::OverlappingSectors));
                }
            }

            let sector_start = usize::try_from(offset)
                .ok()
                .and_then(|value| value.checked_mul(REGION_SECTOR_BYTES))
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
            let allocated_bytes = usize::from(count)
                .checked_mul(REGION_SECTOR_BYTES)
                .ok_or(CompactionError::Region(RegionError::LengthOverflow))?;
            let mut length_bytes = [0_u8; 4];
            read_at(storage, file, sector_start, &mut length_bytes)?;
            let record_len = u32::from_be_bytes(length_bytes);
            if record_len == 0 || u64::from(record_len) > (allocated_bytes - 4) as u64 {
                return Err(CompactionError::Region(RegionError::InvalidChunkLength));
            }
            let mut compression_id = [0_u8; 1];
            read_at(storage, file, sector_start + 4, &mut compression_id)?;
            CompressionKind::try_from(compression_id[0]).map_err(|_| {
                CompactionError::Region(RegionError::UnsupportedCompression(compression_id[0]))
            })?;
        }
        Ok(length)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(CompactionError::Storage(error)),
        (Ok(length), Ok(())) => Ok(length),
    }
}

fn file_matches_snapshot<S: Storage>(
    storage: &mut S,
    path: &str,
    snapshot: &[u8],
) -> Result<bool, CompactionError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = (|| {
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if length != snapshot.len() as u64 {
            return Ok(false);
        }
        let mut buffer = [0_u8; REGION_SECTOR_BYTES];
        let mut offset = 0;
        while offset < snapshot.len() {
            let count = (snapshot.len() - offset).min(buffer.len());
            read_at(storage, file, offset, &mut buffer[..count])?;
            if buffer[..count] != snapshot[offset..offset + count] {
                return Ok(false);
            }
            offset += count;
        }
        Ok(true)
    })();
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(CompactionError::Storage(error)),
        (Ok(matches), Ok(())) => Ok(matches),
    }
}

fn read_at<S: Storage>(
    storage: &mut S,
    file: S::File,
    offset: usize,
    output: &mut [u8],
) -> Result<(), CompactionError> {
    let offset =
        i64::try_from(offset).map_err(|_| CompactionError::Region(RegionError::LengthOverflow))?;
    storage.seek(file, offset, SeekFrom::Start)?;
    read_exact(storage, file, output)?;
    Ok(())
}

fn sync_path<S: Storage>(storage: &mut S, path: &str) -> Result<(), CompactionError> {
    let file = storage.open(path, OpenOptions::READ)?;
    let result = storage.flush(file);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => Err(CompactionError::Storage(error)),
        (Ok(()), Err(error)) => Err(CompactionError::Storage(error)),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn validate_paths(
    region_path: &str,
    temp_path: &str,
    backup_path: &str,
) -> Result<(), CompactionError> {
    if region_path.is_empty()
        || temp_path.is_empty()
        || backup_path.is_empty()
        || region_path.eq_ignore_ascii_case(temp_path)
        || region_path.eq_ignore_ascii_case(backup_path)
        || temp_path.eq_ignore_ascii_case(backup_path)
        || parent_path(region_path) != parent_path(temp_path)
        || parent_path(region_path) != parent_path(backup_path)
    {
        return Err(CompactionError::InvalidPaths);
    }
    Ok(())
}

fn parent_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(index) => &path[..index],
        None => ".",
    }
}

fn path_exists<S: Storage>(storage: &mut S, path: &str) -> Result<bool, CompactionError> {
    let parent = parent_path(path);
    let name = path
        .rsplit('/')
        .next()
        .ok_or(CompactionError::InvalidPaths)?;
    let directory = storage.open_dir(parent)?;
    let result: Result<bool, PlatformError> = (|| {
        let mut entry = DirectoryEntry::new();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                return Ok(false);
            }
            if storage.matches_entry(entry.name(), name.as_bytes()) {
                return Ok(true);
            }
        }
    })();
    let close = storage.close_dir(directory);
    match (result, close) {
        (Err(error), _) => Err(CompactionError::Storage(error)),
        (Ok(_), Err(error)) => Err(CompactionError::Storage(error)),
        (Ok(exists), Ok(())) => Ok(exists),
    }
}

const _: () = assert!(REGION_HEADER_BYTES == 2 * REGION_SECTOR_BYTES);
