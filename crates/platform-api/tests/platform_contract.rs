use rustcraft_platform_api::{
    Buttons, Clock, Diagnostics, ErrorKind, HeapAccounting, Input, InputState, InputTracker,
    Lifecycle, LifecycleEvents, MemorySnapshot, MonotonicClock, OpenOptions, Operation,
    PlatformError, RawInput, SeekFrom, Storage, read_exact, write_all,
};
use std::collections::VecDeque;

#[derive(Default)]
struct SequenceClock(VecDeque<u64>);

impl Clock for SequenceClock {
    fn now_micros(&mut self) -> Result<u64, PlatformError> {
        self.0
            .pop_front()
            .ok_or(PlatformError::new(Operation::Clock, ErrorKind::Backend, -1))
    }
}

#[test]
fn monotonic_clock_rejects_regression() {
    let source = SequenceClock(VecDeque::from([10, 20, 19]));
    let mut clock = MonotonicClock::new(source);
    assert_eq!(clock.now_micros().unwrap(), 10);
    assert_eq!(clock.now_micros().unwrap(), 20);
    let error = clock.now_micros().unwrap_err();
    assert_eq!(error.kind, ErrorKind::ClockRegression);
    assert_eq!(error.operation, Operation::Clock);
}

#[derive(Default)]
struct SequenceInput(VecDeque<RawInput>);

impl Input for SequenceInput {
    fn sample(&mut self) -> Result<RawInput, PlatformError> {
        self.0
            .pop_front()
            .ok_or(PlatformError::new(Operation::Input, ErrorKind::Backend, -2))
    }
}

#[test]
fn input_tracker_reports_held_pressed_and_released_edges() {
    let source = SequenceInput(VecDeque::from([
        RawInput::default(),
        RawInput::new(Buttons::CROSS | Buttons::UP, 129, 127),
        RawInput::new(Buttons::CROSS | Buttons::CIRCLE, 255, 0),
    ]));
    let mut input = InputTracker::new(source);
    assert_eq!(input.sample().unwrap(), InputState::default());
    let second = input.sample().unwrap();
    assert!(second.held.contains(Buttons::CROSS));
    assert!(second.pressed.contains(Buttons::CROSS | Buttons::UP));
    assert!(second.released.is_empty());
    assert_eq!((second.analog_x, second.analog_y), (129, 127));
    let third = input.sample().unwrap();
    assert!(third.held.contains(Buttons::CROSS | Buttons::CIRCLE));
    assert!(third.pressed.contains(Buttons::CIRCLE));
    assert!(third.released.contains(Buttons::UP));
    assert_eq!((third.analog_x, third.analog_y), (255, 0));
}

#[derive(Default)]
struct PendingLifecycle(LifecycleEvents);

impl Lifecycle for PendingLifecycle {
    fn poll_events(&mut self) -> Result<LifecycleEvents, PlatformError> {
        Ok(core::mem::take(&mut self.0))
    }
}

#[test]
fn lifecycle_drain_preserves_exit_suspend_and_resume() {
    let all =
        LifecycleEvents::EXIT_REQUESTED | LifecycleEvents::SUSPENDED | LifecycleEvents::RESUMED;
    let mut lifecycle = PendingLifecycle(all);
    let events = lifecycle.poll_events().unwrap();
    assert!(events.contains(LifecycleEvents::EXIT_REQUESTED));
    assert!(events.contains(LifecycleEvents::SUSPENDED));
    assert!(events.contains(LifecycleEvents::RESUMED));
    assert!(lifecycle.poll_events().unwrap().is_empty());
}

#[derive(Default)]
struct MemoryDiagnostics(MemorySnapshot);

impl Diagnostics for MemoryDiagnostics {
    fn memory_snapshot(&mut self) -> Result<MemorySnapshot, PlatformError> {
        Ok(self.0)
    }
}

#[test]
fn memory_snapshot_keeps_free_ram_largest_block_vram_and_heap_distinct() {
    let mut diagnostics = MemoryDiagnostics(MemorySnapshot {
        free_user_ram: 20 * 1024 * 1024,
        largest_contiguous_user_ram: 12 * 1024 * 1024,
        vram_capacity: 2 * 1024 * 1024,
        tracked_heap_bytes: 3 * 1024 * 1024,
    });
    let snapshot = diagnostics.memory_snapshot().unwrap();
    assert_eq!(snapshot.free_user_ram, 20 * 1024 * 1024);
    assert_eq!(snapshot.largest_contiguous_user_ram, 12 * 1024 * 1024);
    assert_eq!(snapshot.vram_capacity, 2 * 1024 * 1024);
    assert_eq!(snapshot.tracked_heap_bytes, 3 * 1024 * 1024);
}

#[test]
fn heap_accounting_enforces_limit_and_checked_release() {
    let mut heap = HeapAccounting::new(64);
    heap.reserve(40).unwrap();
    assert_eq!(
        heap.reserve(25).unwrap_err().kind,
        ErrorKind::BudgetExceeded
    );
    assert_eq!(heap.current_bytes(), 40);
    assert_eq!(heap.peak_bytes(), 40);
    heap.release(16).unwrap();
    heap.reserve(20).unwrap();
    assert_eq!(heap.current_bytes(), 44);
    assert_eq!(heap.peak_bytes(), 44);
    assert_eq!(heap.release(45).unwrap_err().kind, ErrorKind::InvalidValue);
}

#[test]
fn open_options_and_directory_names_are_validated() {
    assert!(OpenOptions::READ.is_valid());
    assert!(OpenOptions::WRITE.is_valid());
    assert!(!OpenOptions::default().is_valid());
    assert!(
        !OpenOptions {
            create: true,
            ..OpenOptions::default()
        }
        .is_valid()
    );
    assert!(
        !OpenOptions {
            write: true,
            truncate: true,
            append: true,
            ..OpenOptions::default()
        }
        .is_valid()
    );

    let mut entry = rustcraft_platform_api::DirectoryEntry::default();
    entry.set_name(b"region").unwrap();
    assert_eq!(entry.name(), b"region");
    assert_eq!(
        entry.set_name(&[b'x'; 256]).unwrap_err().kind,
        ErrorKind::InvalidValue
    );
}

#[test]
fn heap_accounting_rejects_integer_overflow() {
    let mut heap = HeapAccounting::new(u64::MAX);
    heap.reserve(u64::MAX).unwrap();
    let error = heap.reserve(1).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Overflow);
    assert_eq!(heap.current_bytes(), u64::MAX);
}

#[derive(Clone, Copy)]
enum Failure {
    None,
    Read,
    Write,
    Seek,
    Flush,
}

struct MemoryStorage {
    bytes: Vec<u8>,
    cursor: usize,
    max_read: usize,
    max_write: usize,
    failure: Failure,
    flushes: usize,
}

impl Default for MemoryStorage {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            cursor: 0,
            max_read: usize::MAX,
            max_write: usize::MAX,
            failure: Failure::None,
            flushes: 0,
        }
    }
}

impl MemoryStorage {
    fn fail(operation: Operation) -> PlatformError {
        PlatformError::new(operation, ErrorKind::Backend, -77)
    }
}

impl Storage for MemoryStorage {
    type File = ();
    type Directory = ();

    fn open(&mut self, _path: &str, _options: OpenOptions) -> Result<Self::File, PlatformError> {
        Ok(())
    }

    fn read(&mut self, _file: Self::File, output: &mut [u8]) -> Result<usize, PlatformError> {
        if matches!(self.failure, Failure::Read) {
            return Err(Self::fail(Operation::Read));
        }
        let count = output
            .len()
            .min(self.max_read)
            .min(self.bytes.len().saturating_sub(self.cursor));
        output[..count].copy_from_slice(&self.bytes[self.cursor..self.cursor + count]);
        self.cursor += count;
        Ok(count)
    }

    fn write(&mut self, _file: Self::File, input: &[u8]) -> Result<usize, PlatformError> {
        if matches!(self.failure, Failure::Write) {
            return Err(Self::fail(Operation::Write));
        }
        let count = input.len().min(self.max_write);
        let end = self.cursor + count;
        if end > self.bytes.len() {
            self.bytes.resize(end, 0);
        }
        self.bytes[self.cursor..end].copy_from_slice(&input[..count]);
        self.cursor = end;
        Ok(count)
    }

    fn seek(
        &mut self,
        _file: Self::File,
        offset: i64,
        from: SeekFrom,
    ) -> Result<u64, PlatformError> {
        if matches!(self.failure, Failure::Seek) {
            return Err(Self::fail(Operation::Seek));
        }
        let base = match from {
            SeekFrom::Start => 0_i64,
            SeekFrom::Current => self.cursor as i64,
            SeekFrom::End => self.bytes.len() as i64,
        };
        let position = base + offset;
        if position < 0 {
            return Err(PlatformError::new(
                Operation::Seek,
                ErrorKind::InvalidValue,
                -1,
            ));
        }
        self.cursor = position as usize;
        Ok(position as u64)
    }

    fn flush(&mut self, _file: Self::File) -> Result<(), PlatformError> {
        if matches!(self.failure, Failure::Flush) {
            return Err(Self::fail(Operation::Flush));
        }
        self.flushes += 1;
        Ok(())
    }

    fn close(&mut self, _file: Self::File) -> Result<(), PlatformError> {
        Ok(())
    }

    fn open_dir(&mut self, _path: &str) -> Result<Self::Directory, PlatformError> {
        Ok(())
    }

    fn read_dir(
        &mut self,
        _directory: Self::Directory,
        _entry: &mut rustcraft_platform_api::DirectoryEntry,
    ) -> Result<bool, PlatformError> {
        Ok(false)
    }

    fn close_dir(&mut self, _directory: Self::Directory) -> Result<(), PlatformError> {
        Ok(())
    }

    fn create_dir(&mut self, _path: &str) -> Result<(), PlatformError> {
        Ok(())
    }

    fn rename(&mut self, _from: &str, _to: &str) -> Result<(), PlatformError> {
        Ok(())
    }

    fn remove_file(&mut self, _path: &str) -> Result<(), PlatformError> {
        Ok(())
    }
}

#[test]
fn exact_read_and_write_handle_short_progress() {
    let mut storage = MemoryStorage {
        max_read: 2,
        max_write: 3,
        ..MemoryStorage::default()
    };
    storage.bytes = b"craft".to_vec();
    let mut readback = [0; 5];
    read_exact(&mut storage, (), &mut readback).unwrap();
    assert_eq!(&readback, b"craft");

    storage.cursor = 0;
    storage.bytes.clear();
    write_all(&mut storage, (), b"rustcraft").unwrap();
    assert_eq!(&storage.bytes, b"rustcraft");
}

#[test]
fn exact_read_rejects_eof_and_propagates_read_error() {
    let mut storage = MemoryStorage::default();
    let mut output = [0; 1];
    assert_eq!(
        read_exact(&mut storage, (), &mut output).unwrap_err().kind,
        ErrorKind::UnexpectedEof
    );
    storage.failure = Failure::Read;
    let error = read_exact(&mut storage, (), &mut output).unwrap_err();
    assert_eq!((error.operation, error.code), (Operation::Read, -77));
}

#[test]
fn write_all_rejects_zero_progress_and_propagates_write_error() {
    let mut storage = MemoryStorage {
        max_write: 0,
        ..MemoryStorage::default()
    };
    assert_eq!(
        write_all(&mut storage, (), b"x").unwrap_err().kind,
        ErrorKind::WriteZero
    );
    storage.failure = Failure::Write;
    let error = write_all(&mut storage, (), b"x").unwrap_err();
    assert_eq!((error.operation, error.code), (Operation::Write, -77));
}

#[test]
fn seek_and_flush_failures_keep_backend_operation_and_code() {
    let mut storage = MemoryStorage {
        failure: Failure::Seek,
        ..MemoryStorage::default()
    };
    let seek = storage.seek((), 0, SeekFrom::Start).unwrap_err();
    assert_eq!((seek.operation, seek.code), (Operation::Seek, -77));
    storage.failure = Failure::Flush;
    let flush = storage.flush(()).unwrap_err();
    assert_eq!((flush.operation, flush.code), (Operation::Flush, -77));
}
