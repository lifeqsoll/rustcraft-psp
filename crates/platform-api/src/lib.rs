#![no_std]

//! Portable, allocation-free platform contracts for RustCraft PSP.
//!
//! The gameplay core depends on these traits and value types only. Concrete
//! operating-system calls live in platform backends. File methods deliberately
//! expose partial progress; [`read_exact`] and [`write_all`] provide checked
//! loops for formats that require complete transfers.

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

pub mod input_mapper;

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
    Render,
    Audio,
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

/// A packed 16-bit row cannot be encoded into the supplied byte buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum U16ScanlineEncodeError {
    OutputLengthMismatch,
}

/// A packed 16-bit framebuffer cannot be copied into the supplied byte buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum U16FrameEncodeError {
    InvalidDimensions,
    SourceLengthMismatch,
    OutputLengthMismatch,
    Overflow,
}

/// Encodes packed 16-bit framebuffer words as tightly packed little-endian bytes.
///
/// Pixel channel layout is preserved without interpretation. The source slice
/// contains visible pixels only; stride padding is handled by the caller.
pub fn encode_u16_scanline_le(
    pixels: &[u16],
    output: &mut [u8],
) -> Result<(), U16ScanlineEncodeError> {
    if pixels.len().checked_mul(2) != Some(output.len()) {
        return Err(U16ScanlineEncodeError::OutputLengthMismatch);
    }
    for (pixel, bytes) in pixels.iter().zip(output.chunks_exact_mut(2)) {
        bytes.copy_from_slice(&pixel.to_le_bytes());
    }
    Ok(())
}

/// Encodes visible pixels from a strided 16-bit framebuffer into top-down bytes.
///
/// Source row padding is omitted. Pixel channel layout is preserved without
/// interpretation, and all size calculations are checked before copying.
pub fn encode_u16_frame_top_down(
    source: &[u16],
    source_stride_pixels: usize,
    width: usize,
    height: usize,
    output: &mut [u8],
) -> Result<(), U16FrameEncodeError> {
    if width == 0 || height == 0 || source_stride_pixels < width {
        return Err(U16FrameEncodeError::InvalidDimensions);
    }
    let source_len = source_stride_pixels
        .checked_mul(height)
        .ok_or(U16FrameEncodeError::Overflow)?;
    if source.len() != source_len {
        return Err(U16FrameEncodeError::SourceLengthMismatch);
    }
    let row_bytes = width.checked_mul(2).ok_or(U16FrameEncodeError::Overflow)?;
    let output_len = row_bytes
        .checked_mul(height)
        .ok_or(U16FrameEncodeError::Overflow)?;
    if output.len() != output_len {
        return Err(U16FrameEncodeError::OutputLengthMismatch);
    }

    for row_index in 0..height {
        let source_start = row_index
            .checked_mul(source_stride_pixels)
            .ok_or(U16FrameEncodeError::Overflow)?;
        let source_end = source_start
            .checked_add(width)
            .ok_or(U16FrameEncodeError::Overflow)?;
        let output_start = row_index
            .checked_mul(row_bytes)
            .ok_or(U16FrameEncodeError::Overflow)?;
        let output_end = output_start
            .checked_add(row_bytes)
            .ok_or(U16FrameEncodeError::Overflow)?;
        encode_u16_scanline_le(
            &source[source_start..source_end],
            &mut output[output_start..output_end],
        )
        .map_err(|_| U16FrameEncodeError::OutputLengthMismatch)?;
    }
    Ok(())
}

/// Returns the source pixel offset for a top-down framebuffer row.
///
/// The offset is measured in pixels so callers can use it with a framebuffer
/// stride that is wider than the visible image. Rows outside the visible
/// height and multiplication overflow are rejected.
pub const fn framebuffer_row_offset_top_down(
    output_row: usize,
    source_stride_pixels: usize,
    visible_rows: usize,
) -> Option<usize> {
    if output_row >= visible_rows {
        return None;
    }
    output_row.checked_mul(source_stride_pixels)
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

/// Fixed interval timer driven by monotonic microseconds.
///
/// A due check records the attempt time, so a failed periodic operation waits
/// one full interval before it retries instead of running every frame.
pub struct IntervalTimer {
    interval_micros: u64,
    last_attempt_micros: u64,
}

impl IntervalTimer {
    /// Creates a timer that becomes due `interval_micros` after `now_micros`.
    /// A zero interval is rejected to prevent an every-frame retry loop.
    pub const fn new(interval_micros: u64, now_micros: u64) -> Option<Self> {
        if interval_micros == 0 {
            None
        } else {
            Some(Self {
                interval_micros,
                last_attempt_micros: now_micros,
            })
        }
    }

    /// Returns true once the interval elapses and starts the next interval.
    pub fn due(&mut self, now_micros: u64) -> bool {
        if now_micros.saturating_sub(self.last_attempt_micros) < self.interval_micros {
            return false;
        }
        self.last_attempt_micros = now_micros;
        true
    }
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
    /// Match a directory listing against the spelling used for open/rename.
    /// Case-sensitive backends must keep the exact comparison.
    fn matches_entry(&self, listed: &[u8], requested: &[u8]) -> bool {
        listed == requested
    }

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

/// Checked byte layout for front color, back color, and depth surfaces.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FramebufferLayout {
    width: u16,
    height: u16,
    stride_pixels: u16,
    front_color_offset: u32,
    back_color_offset: u32,
    color_surface_bytes: u32,
    depth_offset: u32,
    total_bytes: u32,
    vram_capacity: u32,
}

impl FramebufferLayout {
    /// Calculates three equally sized surfaces with checked arithmetic.
    /// Offsets and each surface end are rounded up to the requested
    /// power-of-two alignment. The returned size is the exact reserved span.
    pub fn new(
        width: u16,
        height: u16,
        stride_pixels: u16,
        color_bytes_per_pixel: u8,
        depth_bytes_per_pixel: u8,
        alignment: u32,
        vram_capacity: u32,
    ) -> PlatformResult<Self> {
        if width == 0
            || height == 0
            || stride_pixels < width
            || color_bytes_per_pixel == 0
            || depth_bytes_per_pixel == 0
            || !alignment.is_power_of_two()
        {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }

        let row_bytes = u32::from(stride_pixels)
            .checked_mul(u32::from(color_bytes_per_pixel))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        let color_bytes = row_bytes
            .checked_mul(u32::from(height))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        let depth_bytes = u32::from(stride_pixels)
            .checked_mul(u32::from(depth_bytes_per_pixel))
            .and_then(|bytes| bytes.checked_mul(u32::from(height)))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;

        let front_color_offset = 0;
        let back_color_offset = align_up(color_bytes, alignment)?;
        let depth_offset = align_up(
            back_color_offset
                .checked_add(color_bytes)
                .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?,
            alignment,
        )?;
        let total_bytes = align_up(
            depth_offset
                .checked_add(depth_bytes)
                .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?,
            alignment,
        )?;

        if total_bytes > vram_capacity {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::BudgetExceeded,
            ));
        }

        Ok(Self {
            width,
            height,
            stride_pixels,
            front_color_offset,
            back_color_offset,
            color_surface_bytes: color_bytes,
            depth_offset,
            total_bytes,
            vram_capacity,
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub const fn stride_pixels(&self) -> u16 {
        self.stride_pixels
    }

    pub const fn front_color_offset(&self) -> u32 {
        self.front_color_offset
    }

    pub const fn back_color_offset(&self) -> u32 {
        self.back_color_offset
    }

    /// Returns both color-surface offsets in stable front/back order.
    /// Backends can initialize every allocated color page before enabling
    /// scanout, so a cold launch never displays uninitialized eDRAM contents.
    pub const fn color_surface_offsets(&self) -> [u32; 2] {
        [self.front_color_offset, self.back_color_offset]
    }

    /// Returns a color-surface offset only when the requested span covers one
    /// complete front or back color surface. This is useful before reading or
    /// writing a hardware framebuffer through a raw address.
    pub const fn color_surface_offset(&self, offset: u32, span_bytes: u32) -> Option<u32> {
        if span_bytes != self.color_surface_bytes
            || (offset != self.front_color_offset && offset != self.back_color_offset)
        {
            return None;
        }
        match offset.checked_add(span_bytes) {
            Some(end) if end <= self.total_bytes => Some(offset),
            _ => None,
        }
    }

    pub const fn depth_offset(&self) -> u32 {
        self.depth_offset
    }

    pub const fn total_bytes(&self) -> u32 {
        self.total_bytes
    }

    pub const fn remaining_bytes(&self) -> u32 {
        self.vram_capacity - self.total_bytes
    }

    /// Reserves fixed-capacity texture slots immediately after the three
    /// framebuffer surfaces. This keeps PSP texture fetches in eDRAM while
    /// leaving dynamic mesh vertices in main RAM.
    pub fn reserve_texture_slots(
        &self,
        slot_capacity: u32,
        slot_count: u16,
        alignment: u32,
    ) -> PlatformResult<TextureArena> {
        if slot_capacity == 0 || !alignment.is_power_of_two() {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }

        let slot_stride = align_up(slot_capacity, alignment)?;
        let arena_bytes = slot_stride
            .checked_mul(u32::from(slot_count))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        let end_offset = self
            .total_bytes
            .checked_add(arena_bytes)
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        if end_offset > self.vram_capacity {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::BudgetExceeded,
            ));
        }

        Ok(TextureArena {
            start_offset: self.total_bytes,
            slot_capacity,
            slot_stride,
            slot_count,
            end_offset,
        })
    }
}

/// A checked eDRAM range for fixed-capacity texture slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureArena {
    start_offset: u32,
    slot_capacity: u32,
    slot_stride: u32,
    slot_count: u16,
    end_offset: u32,
}

impl TextureArena {
    /// Returns the absolute eDRAM byte offset for a slot, or `None` when the
    /// index is outside this arena.
    pub fn slot_offset(&self, index: u16) -> Option<u32> {
        if index >= self.slot_count {
            return None;
        }
        self.start_offset
            .checked_add(self.slot_stride.checked_mul(u32::from(index))?)
    }

    pub const fn slot_capacity(&self) -> u32 {
        self.slot_capacity
    }

    pub const fn slot_stride(&self) -> u32 {
        self.slot_stride
    }

    pub const fn end_offset(&self) -> u32 {
        self.end_offset
    }

    pub const fn reserved_bytes(&self) -> u32 {
        self.end_offset - self.start_offset
    }
}

fn align_up(value: u32, alignment: u32) -> PlatformResult<u32> {
    value
        .checked_add(alignment - 1)
        .map(|rounded| rounded & !(alignment - 1))
        .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))
}

/// Count, total, and worst observed frame interval. A failed update leaves the
/// previous measurements intact instead of wrapping counters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameMetrics {
    frame_count: u64,
    total_frame_micros: u64,
    worst_frame_micros: u64,
}

impl FrameMetrics {
    pub fn record_frame(&mut self, elapsed_micros: u64) -> PlatformResult<()> {
        let frame_count = self
            .frame_count
            .checked_add(1)
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        let total_frame_micros = self
            .total_frame_micros
            .checked_add(elapsed_micros)
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        self.frame_count = frame_count;
        self.total_frame_micros = total_frame_micros;
        self.worst_frame_micros = self.worst_frame_micros.max(elapsed_micros);
        Ok(())
    }

    pub const fn frame_count(&self) -> u64 {
        self.frame_count
    }

    pub const fn total_frame_micros(&self) -> u64 {
        self.total_frame_micros
    }

    pub const fn worst_frame_micros(&self) -> u64 {
        self.worst_frame_micros
    }

    pub const fn average_frame_micros(&self) -> Option<u64> {
        self.total_frame_micros.checked_div(self.frame_count)
    }
}

/// GU-compatible position/UV/color data, in the order consumed by the PSP GE.
/// UVs are normalized floats; positions use local floating-point coordinates.
/// The 24-byte representation is four-byte aligned and omits unused normals.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderVertex {
    pub uv: [f32; 2],
    /// Packed PSP GU RGBA8888 color.
    pub color: u32,
    pub position: [f32; 3],
}

impl RenderVertex {
    pub const fn new(uv: [f32; 2], color: u32, position: [f32; 3]) -> Self {
        Self {
            uv,
            color,
            position,
        }
    }
}

/// Opaque GU format supported by the PSP backend for the initial textured pass.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureFormat {
    Rgba8888,
    Rgb5650,
}

impl TextureFormat {
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8888 => 4,
            Self::Rgb5650 => 2,
        }
    }
}

/// Validated, caller-owned power-of-two texture data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureData<'a> {
    width: u16,
    height: u16,
    stride_pixels: u16,
    format: TextureFormat,
    pixels: &'a [u8],
}

impl<'a> TextureData<'a> {
    pub fn new(
        width: u16,
        height: u16,
        stride_pixels: u16,
        format: TextureFormat,
        pixels: &'a [u8],
    ) -> PlatformResult<Self> {
        if width == 0
            || height == 0
            || !width.is_power_of_two()
            || !height.is_power_of_two()
            || stride_pixels < width
            || !stride_pixels.is_power_of_two()
            || (pixels.as_ptr() as usize) & 15 != 0
        {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        let expected_len = usize::from(stride_pixels)
            .checked_mul(usize::from(height))
            .and_then(|pixels| pixels.checked_mul(format.bytes_per_pixel()))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        if pixels.len() != expected_len {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(Self {
            width,
            height,
            stride_pixels,
            format,
            pixels,
        })
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub const fn stride_pixels(&self) -> u16 {
        self.stride_pixels
    }

    pub const fn format(&self) -> TextureFormat {
        self.format
    }

    pub const fn pixels(&self) -> &'a [u8] {
        self.pixels
    }

    pub const fn byte_len(&self) -> usize {
        self.pixels.len()
    }
}

/// Tightly packed pixel data for a bounded subrectangle of an uploaded texture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureRegionData<'a> {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    format: TextureFormat,
    pixels: &'a [u8],
}

impl<'a> TextureRegionData<'a> {
    pub fn new(
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        format: TextureFormat,
        pixels: &'a [u8],
    ) -> PlatformResult<Self> {
        let expected_len = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|pixel_count| pixel_count.checked_mul(format.bytes_per_pixel()))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::Overflow))?;
        if width == 0 || height == 0 || pixels.len() != expected_len {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(Self {
            x,
            y,
            width,
            height,
            format,
            pixels,
        })
    }

    pub fn validate_for_texture(
        &self,
        texture_width: u16,
        texture_height: u16,
        texture_format: TextureFormat,
    ) -> PlatformResult<()> {
        let right = self.x.checked_add(self.width);
        let bottom = self.y.checked_add(self.height);
        if texture_format != self.format
            || right.is_none_or(|right| right > texture_width)
            || bottom.is_none_or(|bottom| bottom > texture_height)
        {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(())
    }

    pub const fn x(&self) -> u16 {
        self.x
    }

    pub const fn y(&self) -> u16 {
        self.y
    }

    pub const fn width(&self) -> u16 {
        self.width
    }

    pub const fn height(&self) -> u16 {
        self.height
    }

    pub const fn format(&self) -> TextureFormat {
        self.format
    }

    pub const fn pixels(&self) -> &'a [u8] {
        self.pixels
    }

    pub const fn row_bytes(&self) -> usize {
        self.width as usize * self.format.bytes_per_pixel()
    }
}

/// Mesh pass order matches the expected world renderer submission order.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum RenderPass {
    Opaque,
    Cutout,
    Translucent,
}

/// Tracks the required nondecreasing render-pass order within one submission
/// group. Renderers can start a new group for overlays that must be drawn over
/// the completed world or other UI layers.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RenderPassSequence {
    last: Option<RenderPass>,
}

impl RenderPassSequence {
    pub const fn new() -> Self {
        Self { last: None }
    }

    pub fn begin_group(&mut self) {
        self.last = None;
    }

    pub const fn current(&self) -> Option<RenderPass> {
        self.last
    }

    pub fn allows(&self, pass: RenderPass) -> bool {
        self.last.is_none_or(|last| pass >= last)
    }

    pub fn record(&mut self, pass: RenderPass) {
        self.last = Some(pass);
    }
}

/// A borrowed triangle-list mesh with an optional uploaded texture.
///
/// Renderers may cull back faces; visible exterior faces use counter-clockwise
/// vertex order when viewed from outside the mesh.
#[derive(Clone, Copy, Debug)]
pub struct MeshData<'a> {
    vertices: &'a [RenderVertex],
    texture: Option<TextureHandle>,
    pass: RenderPass,
}

impl<'a> MeshData<'a> {
    pub fn new(
        vertices: &'a [RenderVertex],
        texture: Option<TextureHandle>,
        pass: RenderPass,
    ) -> PlatformResult<Self> {
        if vertices.is_empty() || !vertices.len().is_multiple_of(3) {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(Self {
            vertices,
            texture,
            pass,
        })
    }

    pub const fn vertices(&self) -> &'a [RenderVertex] {
        self.vertices
    }

    pub const fn texture(&self) -> Option<TextureHandle> {
        self.texture
    }

    pub const fn pass(&self) -> RenderPass {
        self.pass
    }
}

/// Opaque index/generation pair that rejects stale mesh references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MeshHandle {
    pub index: u16,
    pub generation: u32,
}

/// Opaque index/generation pair that rejects stale texture references.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextureHandle {
    pub index: u16,
    pub generation: u32,
}

/// Tracks the texture and render pass currently programmed on a renderer.
/// `update` returns true only when the binding or pass-dependent texture
/// function must be programmed again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TextureBindingCache {
    current: Option<(TextureHandle, RenderPass)>,
}

impl TextureBindingCache {
    pub const fn new() -> Self {
        Self { current: None }
    }

    pub fn update(&mut self, texture: TextureHandle, pass: RenderPass) -> bool {
        let next = (texture, pass);
        if self.current == Some(next) {
            false
        } else {
            self.current = Some(next);
            true
        }
    }

    pub fn invalidate(&mut self) {
        self.current = None;
    }
}

/// Column-major transform matrix consumed by GU/GUM.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix4(pub [f32; 16]);

impl Matrix4 {
    pub const fn identity() -> Self {
        Self([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn translation(x: f32, y: f32, z: f32) -> PlatformResult<Self> {
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        let mut matrix = Self::identity();
        matrix.0[12] = x;
        matrix.0[13] = y;
        matrix.0[14] = z;
        Ok(matrix)
    }
}

/// Perspective and view parameters passed to a renderer for each frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    fov_y_degrees: f32,
    aspect: f32,
    near: f32,
    far: f32,
    eye: [f32; 3],
    target: [f32; 3],
    up: [f32; 3],
}

impl Camera {
    pub fn new(
        fov_y_degrees: f32,
        aspect: f32,
        near: f32,
        far: f32,
        eye: [f32; 3],
        target: [f32; 3],
        up: [f32; 3],
    ) -> PlatformResult<Self> {
        let finite = [fov_y_degrees, aspect, near, far]
            .into_iter()
            .chain(eye)
            .chain(target)
            .chain(up)
            .all(f32::is_finite);
        let forward = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let cross = [
            forward[1] * up[2] - forward[2] * up[1],
            forward[2] * up[0] - forward[0] * up[2],
            forward[0] * up[1] - forward[1] * up[0],
        ];
        let non_collinear = cross
            .iter()
            .map(|component| component * component)
            .sum::<f32>();
        if !finite
            || fov_y_degrees <= 0.0
            || fov_y_degrees >= 180.0
            || aspect <= 0.0
            || near <= 0.0
            || far <= near
            || forward == [0.0; 3]
            || !non_collinear.is_finite()
            || non_collinear <= f32::EPSILON
        {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(Self {
            fov_y_degrees,
            aspect,
            near,
            far,
            eye,
            target,
            up,
        })
    }

    pub const fn fov_y_degrees(&self) -> f32 {
        self.fov_y_degrees
    }

    pub const fn aspect(&self) -> f32 {
        self.aspect
    }

    pub const fn near(&self) -> f32 {
        self.near
    }

    pub const fn far(&self) -> f32 {
        self.far
    }

    pub const fn eye(&self) -> [f32; 3] {
        self.eye
    }

    pub const fn target(&self) -> [f32; 3] {
        self.target
    }

    pub const fn up(&self) -> [f32; 3] {
        self.up
    }

    /// Builds a normalized column-major view transform for this camera.
    pub fn view_matrix(&self) -> PlatformResult<Matrix4> {
        let forward = normalize3(subtract3(self.target, self.eye))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::InvalidValue))?;
        let nominal_up = normalize3(self.up)
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::InvalidValue))?;
        let side = normalize3(cross3(forward, nominal_up))
            .ok_or_else(|| PlatformError::contract(Operation::Render, ErrorKind::InvalidValue))?;
        let up = cross3(side, forward);
        let matrix = Matrix4([
            side[0],
            up[0],
            -forward[0],
            0.0,
            side[1],
            up[1],
            -forward[1],
            0.0,
            side[2],
            up[2],
            -forward[2],
            0.0,
            -dot3(side, self.eye),
            -dot3(up, self.eye),
            dot3(forward, self.eye),
            1.0,
        ]);
        if matrix.0.iter().any(|value| !value.is_finite()) {
            return Err(PlatformError::contract(
                Operation::Render,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(matrix)
    }
}

fn normalize3(vector: [f32; 3]) -> Option<[f32; 3]> {
    let scale = vector
        .iter()
        .map(|component| component.abs())
        .fold(0.0_f32, f32::max);
    if !scale.is_finite() || scale == 0.0 {
        return None;
    }
    let scaled = vector.map(|component| component / scale);
    let magnitude = libm::sqrtf(dot3(scaled, scaled));
    if !magnitude.is_finite() || magnitude == 0.0 {
        return None;
    }
    Some(scaled.map(|component| component / magnitude))
}

fn subtract3(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [left[0] - right[0], left[1] - right[1], left[2] - right[2]]
}

fn cross3(left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    [
        left[1] * right[2] - left[2] * right[1],
        left[2] * right[0] - left[0] * right[2],
        left[0] * right[1] - left[1] * right[0],
    ]
}

fn dot3(left: [f32; 3], right: [f32; 3]) -> f32 {
    left[0] * right[0] + left[1] * right[1] + left[2] * right[2]
}

/// Fixed-capacity PCM block limit. Drivers may split a block into hardware DMA
/// buffers, but the platform contract never accepts unbounded audio data.
pub const MAX_PCM_BLOCK_FRAMES: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioChannels {
    Mono,
    Stereo,
}

impl AudioChannels {
    pub const fn count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }
}

/// Borrowed interleaved signed 16-bit PCM block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pcm16Block<'a> {
    sample_rate: u32,
    channels: AudioChannels,
    samples: &'a [i16],
}

impl<'a> Pcm16Block<'a> {
    pub fn new(
        sample_rate: u32,
        channels: AudioChannels,
        samples: &'a [i16],
    ) -> PlatformResult<Self> {
        if sample_rate == 0
            || samples.is_empty()
            || !samples.len().is_multiple_of(channels.count())
            || samples.len() / channels.count() > MAX_PCM_BLOCK_FRAMES
        {
            return Err(PlatformError::contract(
                Operation::Audio,
                ErrorKind::InvalidValue,
            ));
        }
        Ok(Self {
            sample_rate,
            channels,
            samples,
        })
    }

    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub const fn channels(&self) -> AudioChannels {
        self.channels
    }

    pub const fn samples(&self) -> &'a [i16] {
        self.samples
    }

    pub const fn sample_count(&self) -> usize {
        self.samples.len()
    }

    pub const fn frame_count(&self) -> usize {
        self.samples.len() / self.channels.count()
    }
}

/// Portable mesh/texture submission contract. A backend owns copied uploads;
/// the caller may release each handle when its section data is replaced.
pub trait Renderer {
    fn upload_texture(&mut self, texture: TextureData<'_>) -> PlatformResult<TextureHandle>;
    fn update_texture_region(
        &mut self,
        texture: TextureHandle,
        region: TextureRegionData<'_>,
    ) -> PlatformResult<()>;
    fn release_texture(&mut self, texture: TextureHandle) -> PlatformResult<()>;
    fn upload_mesh(&mut self, mesh: MeshData<'_>) -> PlatformResult<MeshHandle>;
    fn release_mesh(&mut self, mesh: MeshHandle) -> PlatformResult<()>;
    fn begin_frame(&mut self, camera: &Camera, clear_color: u32) -> PlatformResult<()>;
    fn draw_mesh(&mut self, mesh: MeshHandle, model: &Matrix4) -> PlatformResult<()>;
    fn submit_frame(&mut self) -> PlatformResult<FrameMetrics>;
}

/// Chooses a reusable buffer slot for a requested capacity.
///
/// The selected free slot has the smallest capacity that already fits. If no
/// free slot fits, the smallest free slot is selected for growth. Ties keep
/// the first candidate, so callers can preserve their stable slot order.
pub fn select_reusable_capacity_slot(
    candidates: impl IntoIterator<Item = (usize, bool, usize)>,
    required_capacity: usize,
) -> Option<usize> {
    let mut smallest_fit: Option<(usize, usize)> = None;
    let mut smallest_free: Option<(usize, usize)> = None;

    for (index, reusable, capacity) in candidates {
        if !reusable {
            continue;
        }

        if capacity >= required_capacity {
            if smallest_fit.is_none_or(|(_, smallest)| capacity < smallest) {
                smallest_fit = Some((index, capacity));
            }
        } else if smallest_free.is_none_or(|(_, smallest)| capacity < smallest) {
            smallest_free = Some((index, capacity));
        }
    }

    smallest_fit.or(smallest_free).map(|(index, _)| index)
}

/// Bounded PCM submission interface, independent of simulation ticking.
pub trait Audio {
    fn queue_pcm(&mut self, block: Pcm16Block<'_>) -> PlatformResult<()>;
}

#[cfg(test)]
mod render_pass_sequence_tests {
    use super::{RenderPass, RenderPassSequence};

    #[test]
    fn pass_order_is_monotonic_within_a_group() {
        let mut sequence = RenderPassSequence::new();
        assert!(sequence.allows(RenderPass::Opaque));
        sequence.record(RenderPass::Opaque);
        assert!(sequence.allows(RenderPass::Cutout));
        sequence.record(RenderPass::Cutout);
        assert!(sequence.allows(RenderPass::Translucent));
        sequence.record(RenderPass::Translucent);
        assert!(!sequence.allows(RenderPass::Cutout));
    }

    #[test]
    fn new_group_allows_cutout_hud_after_translucent_inventory() {
        let mut sequence = RenderPassSequence::new();
        sequence.record(RenderPass::Translucent);
        assert!(!sequence.allows(RenderPass::Cutout));

        sequence.begin_group();
        assert!(sequence.allows(RenderPass::Cutout));
        sequence.record(RenderPass::Cutout);
        assert_eq!(sequence.current(), Some(RenderPass::Cutout));
    }
}

#[cfg(test)]
mod texture_region_data_tests {
    use super::{ErrorKind, TextureFormat, TextureRegionData};

    #[test]
    fn texture_region_accepts_tightly_packed_rgba_pixels() {
        let pixels = [0_u8; 16 * 16 * 4];
        let region = TextureRegionData::new(16, 32, 16, 16, TextureFormat::Rgba8888, &pixels)
            .expect("valid region");

        assert_eq!(region.x(), 16);
        assert_eq!(region.y(), 32);
        assert_eq!(region.width(), 16);
        assert_eq!(region.height(), 16);
        assert_eq!(region.row_bytes(), 64);
        assert!(
            region
                .validate_for_texture(256, 256, TextureFormat::Rgba8888)
                .is_ok()
        );
    }

    #[test]
    fn texture_region_rejects_wrong_byte_lengths_and_out_of_bounds_rectangles() {
        let short_pixels = [0_u8; 16 * 16 * 4 - 1];
        assert_eq!(
            TextureRegionData::new(0, 0, 16, 16, TextureFormat::Rgba8888, &short_pixels)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidValue
        );

        let pixels = [0_u8; 16 * 16 * 4];
        let region = TextureRegionData::new(250, 0, 16, 16, TextureFormat::Rgba8888, &pixels)
            .expect("shape is internally valid");
        assert_eq!(
            region
                .validate_for_texture(256, 256, TextureFormat::Rgba8888)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidValue
        );
    }

    #[test]
    fn texture_region_rejects_format_mismatch_and_overflowing_coordinates() {
        let pixels = [0_u8; 16 * 16 * 4];
        let region = TextureRegionData::new(0, 0, 16, 16, TextureFormat::Rgba8888, &pixels)
            .expect("shape is internally valid");
        assert_eq!(
            region
                .validate_for_texture(256, 256, TextureFormat::Rgb5650)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidValue
        );

        let oversized =
            TextureRegionData::new(u16::MAX, u16::MAX, 16, 16, TextureFormat::Rgba8888, &pixels)
                .expect("shape is internally valid");
        assert_eq!(
            oversized
                .validate_for_texture(u16::MAX, u16::MAX, TextureFormat::Rgba8888)
                .unwrap_err()
                .kind,
            ErrorKind::InvalidValue
        );
    }
}

#[cfg(test)]
mod reusable_capacity_slot_tests {
    use super::select_reusable_capacity_slot;

    #[test]
    fn small_request_uses_the_smallest_sufficient_buffer() {
        let slots = [(0, true, 1024), (1, true, 64), (2, true, 256)];

        assert_eq!(select_reusable_capacity_slot(slots, 32), Some(1));
    }

    #[test]
    fn large_request_grows_the_smallest_free_buffer() {
        let slots = [(0, true, 1024), (1, true, 64), (2, true, 256)];

        assert_eq!(select_reusable_capacity_slot(slots, 2048), Some(1));
    }

    #[test]
    fn occupied_and_retired_slots_are_skipped() {
        let slots = [(0, false, 4096), (1, true, 128), (2, false, 16)];

        assert_eq!(select_reusable_capacity_slot(slots, 256), Some(1));
    }

    #[test]
    fn equal_capacity_slots_keep_the_first_candidate() {
        let slots = [(0, true, 128), (1, true, 128), (2, true, 256)];

        assert_eq!(select_reusable_capacity_slot(slots, 64), Some(0));
    }

    #[test]
    fn no_reusable_slot_returns_none() {
        let slots = [(0, false, 1024), (1, false, 0), (2, false, 4096)];

        assert_eq!(select_reusable_capacity_slot(slots, 1), None);
    }
}
