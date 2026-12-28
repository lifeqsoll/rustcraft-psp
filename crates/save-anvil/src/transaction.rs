//! Journaled, streaming commits for legacy region chunk records.

use alloc::string::String;
use alloc::vec::Vec;
use rustcraft_platform_api::{
    DirectoryEntry, OpenOptions, PlatformError, SeekFrom, Storage, read_exact, write_all,
};

use crate::region::{REGION_HEADER_BYTES, REGION_SECTOR_BYTES};
use crate::{RegionError, RegionLimits, RegionWritePlan};

const JOURNAL_MAGIC: [u8; 4] = *b"RCW1";
const JOURNAL_BYTES: usize = 42;
const JOURNAL_CHECKSUM_OFFSET: usize = JOURNAL_BYTES - 4;
const REGION_INDEX_ENTRIES: usize = 1024;

/// Failure while committing or recovering one copy-on-write region record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransactionError {
    Storage(PlatformError),
    Region(RegionError),
    InvalidPlan,
    InvalidPaths,
    InvalidJournal,
    ActiveJournal,
    ConcurrentModification,
    RegionTooLarge,
    RegionTooShort,
    SnapshotBufferTooSmall,
    AllocationFailed,
}

impl From<PlatformError> for TransactionError {
    fn from(error: PlatformError) -> Self {
        Self::Storage(error)
    }
}

impl From<RegionError> for TransactionError {
    fn from(error: RegionError) -> Self {
        Self::Region(error)
    }
}

#[derive(Clone, Copy)]
struct JournalRecord {
    header_index: usize,
    old_len: usize,
    new_len: usize,
    old_location: [u8; 4],
    old_timestamp: [u8; 4],
    new_location: [u8; 4],
    new_timestamp: [u8; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RegionWriteStage {
    Prepare,
    Append,
    FlushAppend,
    PublishHeader,
    FlushHeader,
    RemoveJournal,
    FlushRemoval,
    Complete,
    Failed(TransactionError),
}

/// A journaled region write that can be advanced in bounded append slices.
///
/// The journal is published before any region payload is appended. The old
/// location and timestamp remain authoritative until all append sectors have
/// been flushed; only then are the two header entries published and flushed.
/// Callers must serialize writes to a region while this job is active.
pub struct RegionWriteJob<F> {
    region_path: String,
    journal_path: String,
    journal_temp_path: String,
    file: Option<F>,
    snapshot_len: usize,
    header_offset: usize,
    timestamp_offset: usize,
    old_location: [u8; 4],
    old_timestamp: [u8; 4],
    journal: [u8; JOURNAL_BYTES],
    plan: RegionWritePlan,
    appended: usize,
    stage: RegionWriteStage,
}

impl<F: Copy> RegionWriteJob<F> {
    /// Validate and own one region write plan. This does not perform I/O.
    pub fn new(
        region_path: &str,
        journal_path: &str,
        journal_temp_path: &str,
        region_snapshot: &[u8],
        plan: RegionWritePlan,
        limits: RegionLimits,
    ) -> Result<Self, TransactionError> {
        validate_paths(region_path, journal_path, journal_temp_path)?;
        let region = crate::RegionFile::parse(region_snapshot, limits)?;
        let sector_bytes = usize::try_from(region.sector_count())
            .ok()
            .and_then(|count| count.checked_mul(REGION_SECTOR_BYTES))
            .ok_or(TransactionError::InvalidPlan)?;
        if plan.sector_offset() != region.sector_count()
            || sector_bytes != region_snapshot.len()
            || plan.header_index() >= REGION_INDEX_ENTRIES
            || plan.append_sectors().is_empty()
            || plan.append_sectors().len() != usize::from(plan.sector_count()) * REGION_SECTOR_BYTES
            || plan.location_entry()[3] != plan.sector_count()
            || decode_sector_offset(plan.location_entry()) != plan.sector_offset()
        {
            return Err(TransactionError::InvalidPlan);
        }

        let new_len = region_snapshot
            .len()
            .checked_add(plan.append_sectors().len())
            .ok_or(TransactionError::RegionTooLarge)?;
        if new_len > limits.max_file_bytes {
            return Err(TransactionError::RegionTooLarge);
        }
        let header_offset = plan
            .header_index()
            .checked_mul(4)
            .ok_or(TransactionError::InvalidPlan)?;
        let timestamp_offset = REGION_SECTOR_BYTES
            .checked_add(header_offset)
            .ok_or(TransactionError::InvalidPlan)?;
        let old_location: [u8; 4] = region_snapshot
            .get(header_offset..header_offset + 4)
            .ok_or(TransactionError::InvalidPlan)?
            .try_into()
            .map_err(|_| TransactionError::InvalidPlan)?;
        let old_timestamp: [u8; 4] = region_snapshot
            .get(timestamp_offset..timestamp_offset + 4)
            .ok_or(TransactionError::InvalidPlan)?
            .try_into()
            .map_err(|_| TransactionError::InvalidPlan)?;
        let journal = encode_journal(JournalRecord {
            header_index: plan.header_index(),
            old_len: region_snapshot.len(),
            new_len,
            old_location,
            old_timestamp,
            new_location: plan.location_entry(),
            new_timestamp: plan.timestamp_entry(),
        })?;

        Ok(Self {
            region_path: copy_path(region_path)?,
            journal_path: copy_path(journal_path)?,
            journal_temp_path: copy_path(journal_temp_path)?,
            file: None,
            snapshot_len: region_snapshot.len(),
            header_offset,
            timestamp_offset,
            old_location,
            old_timestamp,
            journal,
            plan,
            appended: 0,
            stage: RegionWriteStage::Prepare,
        })
    }

    /// Advance journaled persistence. At most `append_budget` payload bytes
    /// are passed to the region file per call; short writes are retried within
    /// that same byte budget. Journal and header records are fixed-size work.
    pub fn step<S: Storage<File = F>>(
        &mut self,
        storage: &mut S,
        append_budget: usize,
    ) -> Result<bool, TransactionError> {
        match self.step_inner(storage, append_budget) {
            Ok(complete) => Ok(complete),
            Err(error) => {
                if let Some(file) = self.file.take() {
                    let _ = storage.close(file);
                }
                self.stage = RegionWriteStage::Failed(error);
                Err(error)
            }
        }
    }

    /// Bytes retained by this job, excluding allocator metadata.
    pub fn memory_bytes(&self) -> usize {
        self.plan
            .memory_bytes()
            .saturating_add(self.region_path.capacity())
            .saturating_add(self.journal_path.capacity())
            .saturating_add(self.journal_temp_path.capacity())
    }

    /// Number of payload bytes the committed record adds to its region file.
    pub fn append_bytes_len(&self) -> usize {
        self.plan.append_sectors().len()
    }

    /// Apply a completed transaction to the caller's resident region snapshot.
    /// This lets a world cache serve another chunk in the same region without
    /// rereading the just-committed file. Failed or in-progress jobs cannot
    /// publish their plan into memory.
    pub fn apply_completed_to_snapshot(
        &self,
        snapshot: &mut Vec<u8>,
    ) -> Result<(), TransactionError> {
        if self.stage != RegionWriteStage::Complete || snapshot.len() != self.snapshot_len {
            return Err(TransactionError::InvalidPlan);
        }
        let location_end = self
            .header_offset
            .checked_add(4)
            .ok_or(TransactionError::InvalidPlan)?;
        let timestamp_end = self
            .timestamp_offset
            .checked_add(4)
            .ok_or(TransactionError::InvalidPlan)?;
        if snapshot.get(self.header_offset..location_end) != Some(self.old_location.as_slice())
            || snapshot.get(self.timestamp_offset..timestamp_end)
                != Some(self.old_timestamp.as_slice())
        {
            return Err(TransactionError::ConcurrentModification);
        }
        let new_len = self
            .snapshot_len
            .checked_add(self.plan.append_sectors().len())
            .ok_or(TransactionError::RegionTooLarge)?;
        snapshot
            .try_reserve_exact(new_len.saturating_sub(snapshot.len()))
            .map_err(|_| TransactionError::AllocationFailed)?;
        snapshot.extend_from_slice(self.plan.append_sectors());
        snapshot
            .get_mut(self.header_offset..location_end)
            .ok_or(TransactionError::InvalidPlan)?
            .copy_from_slice(&self.plan.location_entry());
        snapshot
            .get_mut(self.timestamp_offset..timestamp_end)
            .ok_or(TransactionError::InvalidPlan)?
            .copy_from_slice(&self.plan.timestamp_entry());
        Ok(())
    }

    fn step_inner<S: Storage<File = F>>(
        &mut self,
        storage: &mut S,
        append_budget: usize,
    ) -> Result<bool, TransactionError> {
        loop {
            match self.stage {
                RegionWriteStage::Prepare => {
                    let file = storage.open(&self.region_path, OpenOptions::READ_WRITE)?;
                    self.file = Some(file);
                    let actual_len = file_len(storage, file)?;
                    if actual_len != self.snapshot_len as u64 {
                        return Err(TransactionError::ConcurrentModification);
                    }
                    let mut current_location = [0; 4];
                    let mut current_timestamp = [0; 4];
                    read_at(storage, file, self.header_offset, &mut current_location)?;
                    read_at(storage, file, self.timestamp_offset, &mut current_timestamp)?;
                    if current_location != self.old_location
                        || current_timestamp != self.old_timestamp
                    {
                        return Err(TransactionError::ConcurrentModification);
                    }
                    if path_exists(storage, &self.journal_path)? {
                        return Err(TransactionError::ActiveJournal);
                    }
                    publish_journal(
                        storage,
                        &self.journal_temp_path,
                        &self.journal_path,
                        &self.journal,
                    )?;
                    storage.flush(file)?;
                    self.stage = RegionWriteStage::Append;
                }
                RegionWriteStage::Append => {
                    if self.appended == self.plan.append_sectors().len() {
                        self.stage = RegionWriteStage::FlushAppend;
                        continue;
                    }
                    if append_budget == 0 {
                        return Ok(false);
                    }
                    let remaining = self.plan.append_sectors().len() - self.appended;
                    let count = remaining.min(append_budget);
                    let offset = self
                        .snapshot_len
                        .checked_add(self.appended)
                        .ok_or(TransactionError::RegionTooLarge)?;
                    let offset =
                        i64::try_from(offset).map_err(|_| TransactionError::RegionTooLarge)?;
                    let file = self.file.ok_or(TransactionError::InvalidPlan)?;
                    storage.seek(file, offset, SeekFrom::Start)?;
                    write_all(
                        storage,
                        file,
                        &self.plan.append_sectors()[self.appended..self.appended + count],
                    )?;
                    self.appended += count;
                    if self.appended == self.plan.append_sectors().len() {
                        self.stage = RegionWriteStage::FlushAppend;
                        continue;
                    }
                    return Ok(false);
                }
                RegionWriteStage::FlushAppend => {
                    storage.flush(self.file.ok_or(TransactionError::InvalidPlan)?)?;
                    self.stage = RegionWriteStage::PublishHeader;
                }
                RegionWriteStage::PublishHeader => {
                    let file = self.file.ok_or(TransactionError::InvalidPlan)?;
                    write_at(
                        storage,
                        file,
                        self.header_offset,
                        &self.plan.location_entry(),
                    )?;
                    write_at(
                        storage,
                        file,
                        self.timestamp_offset,
                        &self.plan.timestamp_entry(),
                    )?;
                    self.stage = RegionWriteStage::FlushHeader;
                }
                RegionWriteStage::FlushHeader => {
                    storage.flush(self.file.ok_or(TransactionError::InvalidPlan)?)?;
                    self.stage = RegionWriteStage::RemoveJournal;
                }
                RegionWriteStage::RemoveJournal => {
                    storage.remove_file(&self.journal_path)?;
                    self.stage = RegionWriteStage::FlushRemoval;
                }
                RegionWriteStage::FlushRemoval => {
                    let file = self.file.ok_or(TransactionError::InvalidPlan)?;
                    storage.flush(file)?;
                    self.file = None;
                    storage.close(file)?;
                    self.stage = RegionWriteStage::Complete;
                    return Ok(true);
                }
                RegionWriteStage::Complete => return Ok(true),
                RegionWriteStage::Failed(error) => return Err(error),
            }
        }
    }
}

/// Append and publish a chunk record, leaving an undo journal until the region
/// and journal updates have been flushed successfully.
///
/// `region_snapshot` is used only to validate the expected length and target
/// header values. The implementation does not copy the complete region. If an
/// error is returned, check whether the journal exists and recover it before
/// loading the region. A failure in the final device sync can be reported after
/// the journal was removed; in that case, the already-synced region contains
/// the new record and should be validated before retrying.
pub fn commit_region_write<S: Storage>(
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    journal_temp_path: &str,
    region_snapshot: &[u8],
    plan: &RegionWritePlan,
    limits: RegionLimits,
) -> Result<(), TransactionError> {
    commit_region_write_owned(
        storage,
        region_path,
        journal_path,
        journal_temp_path,
        region_snapshot,
        plan.clone(),
        limits,
    )
}

/// Synchronously complete a transaction using the same state machine as the
/// cooperative writer. The plan is consumed so its append buffer is not
/// duplicated on constrained platforms.
pub fn commit_region_write_owned<S: Storage>(
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    journal_temp_path: &str,
    region_snapshot: &[u8],
    plan: RegionWritePlan,
    limits: RegionLimits,
) -> Result<(), TransactionError> {
    let mut job = RegionWriteJob::<S::File>::new(
        region_path,
        journal_path,
        journal_temp_path,
        region_snapshot,
        plan,
        limits,
    )?;
    while !job.step(storage, usize::MAX)? {}
    Ok(())
}

/// Roll back a region with a published transaction journal.
///
/// Callers must check for the sidecar during world recovery and invoke this
/// function only when it exists. Invalid journals are left untouched and do
/// not modify the region.
pub fn recover_region_write<S: Storage>(
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    limits: RegionLimits,
) -> Result<(), TransactionError> {
    if region_path == journal_path || region_path.is_empty() || journal_path.is_empty() {
        return Err(TransactionError::InvalidPaths);
    }
    let journal_file = storage.open(journal_path, OpenOptions::READ)?;
    let journal_result = (|| {
        let length = file_len(storage, journal_file)?;
        if length != JOURNAL_BYTES as u64 {
            return Err(TransactionError::InvalidJournal);
        }
        let mut bytes = [0_u8; JOURNAL_BYTES];
        read_at(storage, journal_file, 0, &mut bytes)?;
        decode_journal(&bytes)
    })();
    let journal_close = storage.close(journal_file);
    let journal = match (journal_result, journal_close) {
        (Err(error), _) => return Err(error),
        (Ok(_), Err(error)) => return Err(TransactionError::Storage(error)),
        (Ok(journal), Ok(())) => journal,
    };
    if journal.new_len > limits.max_file_bytes || journal.old_len < REGION_HEADER_BYTES {
        return Err(TransactionError::InvalidJournal);
    }

    let region_file = storage.open(region_path, OpenOptions::READ_WRITE)?;
    let result = (|| {
        let length = usize::try_from(file_len(storage, region_file)?)
            .map_err(|_| TransactionError::InvalidJournal)?;
        if length < journal.old_len {
            return Err(TransactionError::RegionTooShort);
        }
        if length > journal.new_len || length > limits.max_file_bytes {
            return Err(TransactionError::InvalidJournal);
        }
        pad_region_to_new_length(storage, region_file, length, journal.new_len)?;

        let header_offset = journal
            .header_index
            .checked_mul(4)
            .ok_or(TransactionError::InvalidJournal)?;
        let timestamp_offset = REGION_SECTOR_BYTES
            .checked_add(header_offset)
            .ok_or(TransactionError::InvalidJournal)?;
        write_at(storage, region_file, header_offset, &journal.old_location)?;
        write_at(
            storage,
            region_file,
            timestamp_offset,
            &journal.old_timestamp,
        )?;
        storage.flush(region_file)?;
        storage.remove_file(journal_path)?;
        storage.flush(region_file)?;
        Ok(())
    })();
    let close = storage.close(region_file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(TransactionError::Storage(error)),
        (Ok(()), Ok(())) => Ok(()),
    }
}

/// Recover a pending write journal, then read and validate the region into a
/// caller-owned bounded buffer.
///
/// This is the safe entry point for loading a region that may have been
/// interrupted during a chunk write. The journal is checked and recovered
/// before the region file is opened for reading. `output` must be large enough
/// for the region's actual size after recovery. Recovery can leave safely
/// unreferenced append sectors at the end, so this can exceed the previous file
/// size. Otherwise this function returns
/// [`TransactionError::SnapshotBufferTooSmall`]. Access to this region must be
/// serialized with other writers for the duration of loading and saving.
pub fn read_region_snapshot_recovering<S: Storage>(
    storage: &mut S,
    region_path: &str,
    journal_path: &str,
    output: &mut [u8],
    limits: RegionLimits,
) -> Result<usize, TransactionError> {
    validate_recovery_paths(region_path, journal_path)?;
    if path_exists(storage, journal_path)? {
        recover_region_write(storage, region_path, journal_path, limits)?;
    }

    let region_file = storage.open(region_path, OpenOptions::READ)?;
    let result = (|| {
        let length = file_len(storage, region_file)?;
        if length > limits.max_file_bytes as u64 {
            return Err(TransactionError::RegionTooLarge);
        }
        if length < REGION_HEADER_BYTES as u64 {
            return Err(TransactionError::RegionTooShort);
        }
        let length = usize::try_from(length).map_err(|_| TransactionError::RegionTooLarge)?;
        if length > output.len() {
            return Err(TransactionError::SnapshotBufferTooSmall);
        }
        storage.seek(region_file, 0, SeekFrom::Start)?;
        read_exact(storage, region_file, &mut output[..length])?;
        crate::RegionFile::parse(&output[..length], limits)?;
        Ok(length)
    })();
    let close = storage.close(region_file);
    match (result, close) {
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(TransactionError::Storage(error)),
        (Ok(length), Ok(())) => Ok(length),
    }
}

fn publish_journal<S: Storage>(
    storage: &mut S,
    temp_path: &str,
    journal_path: &str,
    bytes: &[u8; JOURNAL_BYTES],
) -> Result<(), TransactionError> {
    let file = storage.open(
        temp_path,
        OpenOptions {
            read: false,
            write: true,
            create: true,
            truncate: true,
            append: false,
        },
    )?;
    let result = write_all(storage, file, bytes)
        .and_then(|()| storage.flush(file))
        .map_err(TransactionError::Storage);
    let close = storage.close(file);
    match (result, close) {
        (Err(error), _) => return Err(error),
        (Ok(()), Err(error)) => return Err(TransactionError::Storage(error)),
        (Ok(()), Ok(())) => {}
    }
    storage.rename(temp_path, journal_path)?;
    Ok(())
}

fn encode_journal(record: JournalRecord) -> Result<[u8; JOURNAL_BYTES], TransactionError> {
    if record.header_index >= REGION_INDEX_ENTRIES
        || record.old_len < REGION_HEADER_BYTES
        || !record.old_len.is_multiple_of(REGION_SECTOR_BYTES)
        || record.new_len <= record.old_len
        || !record.new_len.is_multiple_of(REGION_SECTOR_BYTES)
        || decode_sector_offset(record.new_location) as usize * REGION_SECTOR_BYTES
            != record.old_len
        || record.new_location[3] == 0
    {
        return Err(TransactionError::InvalidPlan);
    }
    let expected_new_len = record
        .old_len
        .checked_add(usize::from(record.new_location[3]) * REGION_SECTOR_BYTES)
        .ok_or(TransactionError::InvalidPlan)?;
    if expected_new_len != record.new_len {
        return Err(TransactionError::InvalidPlan);
    }

    let mut bytes = [0_u8; JOURNAL_BYTES];
    bytes[..4].copy_from_slice(&JOURNAL_MAGIC);
    bytes[4..6].copy_from_slice(&(record.header_index as u16).to_be_bytes());
    bytes[6..14].copy_from_slice(&(record.old_len as u64).to_be_bytes());
    bytes[14..22].copy_from_slice(&(record.new_len as u64).to_be_bytes());
    bytes[22..26].copy_from_slice(&record.old_location);
    bytes[26..30].copy_from_slice(&record.old_timestamp);
    bytes[30..34].copy_from_slice(&record.new_location);
    bytes[34..38].copy_from_slice(&record.new_timestamp);
    let checksum = crc32(&bytes[..JOURNAL_CHECKSUM_OFFSET]);
    bytes[JOURNAL_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_be_bytes());
    Ok(bytes)
}

fn decode_journal(bytes: &[u8; JOURNAL_BYTES]) -> Result<JournalRecord, TransactionError> {
    let checksum = u32::from_be_bytes(
        bytes[JOURNAL_CHECKSUM_OFFSET..]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
    );
    if bytes[..4] != JOURNAL_MAGIC || crc32(&bytes[..JOURNAL_CHECKSUM_OFFSET]) != checksum {
        return Err(TransactionError::InvalidJournal);
    }
    let header_index = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let old_len = usize::try_from(u64::from_be_bytes(
        bytes[6..14]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
    ))
    .map_err(|_| TransactionError::InvalidJournal)?;
    let new_len = usize::try_from(u64::from_be_bytes(
        bytes[14..22]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
    ))
    .map_err(|_| TransactionError::InvalidJournal)?;
    let record = JournalRecord {
        header_index,
        old_len,
        new_len,
        old_location: bytes[22..26]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
        old_timestamp: bytes[26..30]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
        new_location: bytes[30..34]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
        new_timestamp: bytes[34..38]
            .try_into()
            .map_err(|_| TransactionError::InvalidJournal)?,
    };
    let checked = encode_journal(record).map_err(|_| TransactionError::InvalidJournal)?;
    if checked != *bytes {
        return Err(TransactionError::InvalidJournal);
    }
    Ok(record)
}

fn file_len<S: Storage>(storage: &mut S, file: S::File) -> Result<u64, TransactionError> {
    Ok(storage.seek(file, 0, SeekFrom::End)?)
}

fn read_at<S: Storage>(
    storage: &mut S,
    file: S::File,
    offset: usize,
    output: &mut [u8],
) -> Result<(), TransactionError> {
    let offset = i64::try_from(offset).map_err(|_| TransactionError::InvalidPlan)?;
    storage.seek(file, offset, SeekFrom::Start)?;
    read_exact(storage, file, output)?;
    Ok(())
}

fn write_at<S: Storage>(
    storage: &mut S,
    file: S::File,
    offset: usize,
    input: &[u8],
) -> Result<(), TransactionError> {
    let offset = i64::try_from(offset).map_err(|_| TransactionError::InvalidPlan)?;
    storage.seek(file, offset, SeekFrom::Start)?;
    write_all(storage, file, input)?;
    Ok(())
}

fn pad_region_to_new_length<S: Storage>(
    storage: &mut S,
    file: S::File,
    mut current_len: usize,
    new_len: usize,
) -> Result<(), TransactionError> {
    let zeros = [0_u8; REGION_SECTOR_BYTES];
    while current_len < new_len {
        let count = (new_len - current_len).min(zeros.len());
        write_at(storage, file, current_len, &zeros[..count])?;
        current_len += count;
    }
    Ok(())
}

fn decode_sector_offset(location: [u8; 4]) -> u32 {
    u32::from_be_bytes([0, location[0], location[1], location[2]])
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn validate_paths(
    region_path: &str,
    journal_path: &str,
    journal_temp_path: &str,
) -> Result<(), TransactionError> {
    if region_path.is_empty()
        || journal_path.is_empty()
        || journal_temp_path.is_empty()
        || region_path == journal_path
        || region_path == journal_temp_path
        || journal_path == journal_temp_path
        || parent_path(region_path) != parent_path(journal_path)
        || parent_path(region_path) != parent_path(journal_temp_path)
    {
        return Err(TransactionError::InvalidPaths);
    }
    Ok(())
}

fn validate_recovery_paths(region_path: &str, journal_path: &str) -> Result<(), TransactionError> {
    if region_path.is_empty()
        || journal_path.is_empty()
        || region_path == journal_path
        || parent_path(region_path) != parent_path(journal_path)
    {
        return Err(TransactionError::InvalidPaths);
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

fn copy_path(path: &str) -> Result<String, TransactionError> {
    let mut owned = String::new();
    owned
        .try_reserve_exact(path.len())
        .map_err(|_| TransactionError::AllocationFailed)?;
    owned.push_str(path);
    Ok(owned)
}

fn path_exists<S: Storage>(storage: &mut S, path: &str) -> Result<bool, TransactionError> {
    let parent = parent_path(path);
    let Some(name) = path.rsplit('/').next() else {
        return Err(TransactionError::InvalidPaths);
    };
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
        (Err(error), _) => Err(error.into()),
        (Ok(_), Err(error)) => Err(TransactionError::Storage(error)),
        (Ok(exists), Ok(())) => Ok(exists),
    }
}

const _: () = assert!(REGION_HEADER_BYTES == 2 * REGION_SECTOR_BYTES);
