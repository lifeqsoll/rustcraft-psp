#![no_std]

//! Portable, allocation-free platform contracts for RustCraft PSP.
//!
//! The gameplay core depends on these traits and value types only. Concrete
//! operating-system calls live in platform backends. File methods deliberately
//! expose partial progress; [`read_exact`] and [`write_all`] provide checked
//! loops for formats that require complete transfers.

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

/// Operation being performed when a platform error occurred.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Clock,
    Input,
    Lifecycle,
    Open,
    Read,
    Write,
    Seek,
    Flush,
    Close,
    OpenDirectory,
    ReadDirectory,
    CloseDirectory,
    CreateDirectory,
    Rename,
    Remove,
    Memory,
    Heap,
}

/// Stable error category independent of any particular platform SDK.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    /// The platform returned an error; `PlatformError::code` preserves it.
    Backend,
    /// An exact read reached end of file before filling its destination.
    UnexpectedEof,
    /// A write operation made no progress before all bytes were written.
    WriteZero,
    /// A caller or backend supplied an invalid value or impossible count.
    InvalidValue,
    /// A clock sample moved backwards.
    ClockRegression,
    /// A checked byte count overflowed.
    Overflow,
    /// A reservation would exceed the configured budget.
    BudgetExceeded,
    /// The requested operation is unavailable on this backend.
    Unsupported,
}

/// Platform failure with a stable operation/category and an optional raw code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlatformError {
    pub operation: Operation,
    pub kind: ErrorKind,
    /// Raw backend error code, or zero for errors detected by this crate.
    pub code: i32,
}

impl PlatformError {
    pub const fn new(operation: Operation, kind: ErrorKind, code: i32) -> Self {
        Self {
            operation,
            kind,
            code,
        }
    }

    const fn contract(operation: Operation, kind: ErrorKind) -> Self {
        Self::new(operation, kind, 0)
    }
}

pub type PlatformResult<T> = Result<T, PlatformError>;

/// Source of monotonically increasing microseconds.
pub trait Clock {
    fn now_micros(&mut self) -> PlatformResult<u64>;
}

/// Validates a backend clock and rejects regressions without altering the last
/// accepted timestamp. This keeps suspend handling explicit at the caller.
pub struct MonotonicClock<C> {
    source: C,
    last: Option<u64>,
}

impl<C> MonotonicClock<C> {
    pub const fn new(source: C) -> Self {
        Self { source, last: None }
    }

    pub fn into_inner(self) -> C {
        self.source
    }
}

impl<C: Clock> Clock for MonotonicClock<C> {
    fn now_micros(&mut self) -> PlatformResult<u64> {
        let now = self.source.now_micros()?;
        if self.last.is_some_and(|last| now < last) {
            return Err(PlatformError::contract(
                Operation::Clock,
                ErrorKind::ClockRegression,
            ));
        }
        self.last = Some(now);
        Ok(now)
    }
}

/// Project-owned digital button bits. PSP HOME/menu buttons are intentionally
/// absent because they are not readable by a user-mode EBOOT.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons(u32);

impl Buttons {
    pub const NONE: Self = Self(0);
    pub const SELECT: Self = Self(1 << 0);
    pub const START: Self = Self(1 << 1);
    pub const UP: Self = Self(1 << 2);
    pub const RIGHT: Self = Self(1 << 3);
    pub const DOWN: Self = Self(1 << 4);
    pub const LEFT: Self = Self(1 << 5);
    pub const L_TRIGGER: Self = Self(1 << 6);
    pub const R_TRIGGER: Self = Self(1 << 7);
    pub const TRIANGLE: Self = Self(1 << 8);
    pub const CIRCLE: Self = Self(1 << 9);
    pub const CROSS: Self = Self(1 << 10);
    pub const SQUARE: Self = Self(1 << 11);
    pub const ALL: Self = Self((1 << 12) - 1);

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & Self::ALL.0)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl BitOr for Buttons {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self::from_bits_truncate(self.0 | rhs.0)
    }
}

impl BitOrAssign for Buttons {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

impl BitAnd for Buttons {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self::from_bits_truncate(self.0 & rhs.0)
    }
}

impl BitAndAssign for Buttons {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = *self & rhs;
    }
}

impl Not for Buttons {
    type Output = Self;

    fn not(self) -> Self::Output {
        Self::from_bits_truncate(!self.0)
    }
}

/// Raw sample from a platform input backend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RawInput {
    pub held: Buttons,
    /// Unsigned raw axis value; 128 is the center position.
    pub analog_x: u8,
    pub analog_y: u8,
}

impl RawInput {
    pub const fn new(held: Buttons, analog_x: u8, analog_y: u8) -> Self {
        Self {
            held,
            analog_x,
            analog_y,
        }
    }
}

/// One controller sample with press/release edges relative to the previous one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InputState {
    pub held: Buttons,
    pub pressed: Buttons,
    pub released: Buttons,
    pub analog_x: u8,
    pub analog_y: u8,
}

/// Raw controller input source.
pub trait Input {
    fn sample(&mut self) -> PlatformResult<RawInput>;
}

/// Derives stable pressed/released edges from sequential raw samples.
pub struct InputTracker<I> {
    source: I,
    previous: Buttons,
}

impl<I> InputTracker<I> {
    pub const fn new(source: I) -> Self {
        Self {
            source,
            previous: Buttons::NONE,
        }
    }

    pub fn into_inner(self) -> I {
        self.source
    }
}

impl<I: Input> InputTracker<I> {
    pub fn sample(&mut self) -> PlatformResult<InputState> {
        let raw = self.source.sample()?;
        let state = InputState {
            held: raw.held,
            pressed: raw.held & !self.previous,
            released: self.previous & !raw.held,
            analog_x: raw.analog_x,
            analog_y: raw.analog_y,
        };
        self.previous = raw.held;
        Ok(state)
    }
}

/// Lifecycle signals consumed by the main loop. Callbacks should only publish
/// these bits; callers perform saving and shutdown outside callback context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LifecycleEvents(u8);

impl LifecycleEvents {
    pub const NONE: Self = Self(0);
    pub const EXIT_REQUESTED: Self = Self(1 << 0);
    pub const SUSPENDED: Self = Self(1 << 1);
    pub const RESUMED: Self = Self(1 << 2);
    pub const ALL: Self = Self((1 << 3) - 1);

    pub const fn from_bits_truncate(bits: u8) -> Self {
        Self(bits & Self::ALL.0)
    }

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, event: Self) -> bool {
        self.0 & event.0 == event.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, events: Self) {
        *self |= events;
    }
}

impl BitOr for LifecycleEvents {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self::from_bits_truncate(self.0 | rhs.0)
    }
}

impl BitOrAssign for LifecycleEvents {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = *self | rhs;
    }
}

impl core::ops::BitAnd for LifecycleEvents {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self::from_bits_truncate(self.0 & rhs.0)
    }
}

impl core::ops::BitAndAssign for LifecycleEvents {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = *self & rhs;
    }
}

impl Not for LifecycleEvents {
    type Output = Self;

    fn not(self) -> Self::Output {
        Self::from_bits_truncate(!self.0)
    }
}

impl Default for LifecycleEvents {
    fn default() -> Self {
        Self::NONE
    }
}

/// Source of pending exit/suspend/resume notifications.
pub trait Lifecycle {
    /// Processes pending platform callbacks, then returns and clears all events
    /// accumulated since the previous call.
    fn poll_events(&mut self) -> PlatformResult<LifecycleEvents>;
}

/// File open behavior requested from a storage backend.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub create: bool,
    pub truncate: bool,
    pub append: bool,
}

impl OpenOptions {
    pub const READ: Self = Self {
        read: true,
        write: false,
        create: false,
        truncate: false,
        append: false,
    };
    pub const WRITE: Self = Self {
        read: false,
        write: true,
        create: false,
        truncate: false,
        append: false,
    };
    pub const READ_WRITE: Self = Self {
        read: true,
        write: true,
        create: false,
        truncate: false,
        append: false,
    };

    pub const fn is_valid(self) -> bool {
        if self.truncate && self.append {
            return false;
        }
        if self.create || self.truncate || self.append {
            self.write
        } else {
            self.read || self.write
        }
    }
}

/// Reference point for a file seek.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeekFrom {
    Start,
    Current,
    End,
}

/// Fixed-size directory item with a byte-preserving name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectoryEntry {
    pub name: [u8; 255],
    pub name_len: u8,
    pub is_directory: bool,
    pub size_bytes: u64,
}

impl DirectoryEntry {
    pub const fn new() -> Self {
        Self {
            name: [0; 255],
            name_len: 0,
            is_directory: false,
            size_bytes: 0,
        }
    }

    pub fn set_name(&mut self, name: &[u8]) -> PlatformResult<()> {
        if name.len() > self.name.len() {
            return Err(PlatformError::contract(
                Operation::ReadDirectory,
                ErrorKind::InvalidValue,
            ));
        }
        self.name[..name.len()].copy_from_slice(name);
        self.name_len = name.len() as u8;
        Ok(())
    }

    pub fn name(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

impl Default for DirectoryEntry {
    fn default() -> Self {
        Self::new()
    }
}

/// Files, directories, rename and explicit flush operations required by the
/// persistence layer. Implementations preserve raw backend codes in errors.
pub trait Storage {
    type File: Copy;
    type Directory: Copy;

    fn open(&mut self, path: &str, options: OpenOptions) -> PlatformResult<Self::File>;
    fn read(&mut self, file: Self::File, output: &mut [u8]) -> PlatformResult<usize>;
    fn write(&mut self, file: Self::File, input: &[u8]) -> PlatformResult<usize>;
    fn seek(&mut self, file: Self::File, offset: i64, from: SeekFrom) -> PlatformResult<u64>;
    fn flush(&mut self, file: Self::File) -> PlatformResult<()>;
    fn close(&mut self, file: Self::File) -> PlatformResult<()>;
    fn open_dir(&mut self, path: &str) -> PlatformResult<Self::Directory>;
    /// Writes the next item and returns false at end of directory.
    fn read_dir(
        &mut self,
        directory: Self::Directory,
        entry: &mut DirectoryEntry,
    ) -> PlatformResult<bool>;
    fn close_dir(&mut self, directory: Self::Directory) -> PlatformResult<()>;
    fn create_dir(&mut self, path: &str) -> PlatformResult<()>;
    fn rename(&mut self, from: &str, to: &str) -> PlatformResult<()>;
    fn remove_file(&mut self, path: &str) -> PlatformResult<()>;
}

/// Fill a destination, tolerating legal short reads and rejecting EOF or an
/// impossible backend byte count.
pub fn read_exact<S: Storage>(
    storage: &mut S,
    file: S::File,
    output: &mut [u8],
) -> PlatformResult<()> {
    let mut filled = 0;
    while filled < output.len() {
        let remaining = &mut output[filled..];
        let count = storage.read(file, remaining)?;
        if count > remaining.len() {
            return Err(PlatformError::contract(
                Operation::Read,
                ErrorKind::InvalidValue,
            ));
        }
        if count == 0 {
            return Err(PlatformError::contract(
                Operation::Read,
                ErrorKind::UnexpectedEof,
            ));
        }
        filled += count;
    }
    Ok(())
}

/// Write all bytes, tolerating legal short writes and rejecting zero progress
/// or an impossible backend byte count.
pub fn write_all<S: Storage>(storage: &mut S, file: S::File, input: &[u8]) -> PlatformResult<()> {
    let mut written = 0;
    while written < input.len() {
        let remaining = &input[written..];
        let count = storage.write(file, remaining)?;
        if count > remaining.len() {
            return Err(PlatformError::contract(
                Operation::Write,
                ErrorKind::InvalidValue,
            ));
        }
        if count == 0 {
            return Err(PlatformError::contract(
                Operation::Write,
                ErrorKind::WriteZero,
            ));
        }
        written += count;
    }
    Ok(())
}

/// Snapshot keeping free memory, largest contiguous allocation, VRAM, and
/// explicitly tracked RustCraft heap usage separate.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MemorySnapshot {
    pub free_user_ram: u64,
    pub largest_contiguous_user_ram: u64,
    pub vram_capacity: u64,
    pub tracked_heap_bytes: u64,
}

/// Runtime memory query supplied by a platform backend.
pub trait Diagnostics {
    fn memory_snapshot(&mut self) -> PlatformResult<MemorySnapshot>;
}

/// Checked byte ledger for allocations managed by RustCraft quotas. This is
/// not an operating-system free-memory query; backends report those separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeapAccounting {
    limit: u64,
    current: u64,
    peak: u64,
}

impl HeapAccounting {
    pub const fn new(limit: u64) -> Self {
        Self {
            limit,
            current: 0,
            peak: 0,
        }
    }

    pub const fn limit_bytes(&self) -> u64 {
        self.limit
    }

    pub const fn current_bytes(&self) -> u64 {
        self.current
    }

    pub const fn peak_bytes(&self) -> u64 {
        self.peak
    }

    pub fn reserve(&mut self, bytes: u64) -> PlatformResult<()> {
        let next = self
            .current
            .checked_add(bytes)
            .ok_or_else(|| PlatformError::contract(Operation::Heap, ErrorKind::Overflow))?;
        if next > self.limit {
            return Err(PlatformError::contract(
                Operation::Heap,
                ErrorKind::BudgetExceeded,
            ));
        }
        self.current = next;
        self.peak = self.peak.max(next);
        Ok(())
    }

    pub fn release(&mut self, bytes: u64) -> PlatformResult<()> {
        self.current = self
            .current
            .checked_sub(bytes)
            .ok_or_else(|| PlatformError::contract(Operation::Heap, ErrorKind::InvalidValue))?;
        Ok(())
    }
}
