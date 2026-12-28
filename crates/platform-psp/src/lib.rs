#![no_std]

//! User-mode PSP implementation of RustCraft's platform contracts.
//!
//! The crate is built for `mipsel-sony-psp` through the pinned rust-psp SDK.
//! The only process-wide state is the lifecycle callback event byte; one
//! lifecycle backend is supported per EBOOT process.

extern crate alloc;

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use psp::sys::{
    self, CtrlButtons as PspButtons, IoOpenFlags, IoStatMode, IoWhence, PowerInfo, SceIoDirent,
    SceUid,
};
use rustcraft_platform_api::{
    Buttons, Clock, Diagnostics, DirectoryEntry, ErrorKind, HeapAccounting, Input, Lifecycle,
    LifecycleEvents, MemorySnapshot, MonotonicClock, OpenOptions, Operation, PlatformError,
    PlatformResult, RawInput, SeekFrom, Storage,
};

mod display_pages;
mod framebuffer_snapshot;
mod graphics;
mod vram_address;
#[cfg(feature = "framebuffer-snapshot")]
pub use graphics::FramebufferAudit;
pub use graphics::{PspAudio, PspRenderer};

type PspMonotonicClock = MonotonicClock<PspClock>;

static LIFECYCLE_EVENTS: AtomicU8 = AtomicU8::new(0);
static LIFECYCLE_REGISTERED: AtomicBool = AtomicBool::new(false);

const MEMORY_STICK_DEVICE: &[u8] = b"ms0:\0";
const PATH_BUFFER_LEN: usize = 256;

fn backend_error(operation: Operation, code: i32) -> PlatformError {
    PlatformError::new(operation, ErrorKind::Backend, code)
}

fn invalid_value(operation: Operation) -> PlatformError {
    PlatformError::new(operation, ErrorKind::InvalidValue, 0)
}

fn c_path(path: &str, operation: Operation) -> PlatformResult<[u8; PATH_BUFFER_LEN]> {
    let bytes = path.as_bytes();
    if bytes.len() >= PATH_BUFFER_LEN || bytes.contains(&0) {
        return Err(invalid_value(operation));
    }
    let mut output = [0; PATH_BUFFER_LEN];
    output[..bytes.len()].copy_from_slice(bytes);
    Ok(output)
}

/// PSP system-time timer. The returned counter is microseconds since boot.
pub struct PspClock;

impl Clock for PspClock {
    fn now_micros(&mut self) -> PlatformResult<u64> {
        // SAFETY: This zero-argument user-mode syscall returns the current
        // system time in microseconds; a negative result is an SCE error.
        let sample = unsafe { sys::sceKernelGetSystemTimeWide() };
        if sample < 0 {
            Err(backend_error(Operation::Clock, sample as i32))
        } else {
            Ok(sample as u64)
        }
    }
}

/// User-mode controller sampler. HOME is not exposed by the PSP SDK in
/// user-mode and is reported through the exit callback instead.
pub struct PspInput {
    sample: sys::SceCtrlData,
}

impl PspInput {
    pub fn initialize() -> PlatformResult<Self> {
        // SAFETY: Both calls configure user-mode controller sampling.
        let cycle = unsafe { sys::sceCtrlSetSamplingCycle(0) };
        if cycle < 0 {
            return Err(backend_error(Operation::Input, cycle));
        }
        // SAFETY: Analog is required to expose the PSP stick axes.
        let mode = unsafe { sys::sceCtrlSetSamplingMode(sys::CtrlMode::Analog) };
        if mode < 0 {
            return Err(backend_error(Operation::Input, mode));
        }
        Ok(Self {
            sample: sys::SceCtrlData {
                timestamp: 0,
                buttons: PspButtons::empty(),
                lx: 128,
                ly: 128,
                rsrv: [0; 6],
            },
        })
    }
}

impl Input for PspInput {
    fn sample(&mut self) -> PlatformResult<RawInput> {
        // SAFETY: `sample` is a valid writable SceCtrlData and count is one.
        let result = unsafe { sys::sceCtrlReadBufferPositive(&mut self.sample, 1) };
        if result < 0 {
            return Err(backend_error(Operation::Input, result));
        }
        if result == 0 {
            return Err(invalid_value(Operation::Input));
        }

        let source = self.sample.buttons;
        let mut buttons = Buttons::NONE;
        if source.contains(PspButtons::SELECT) {
            buttons |= Buttons::SELECT;
        }
        if source.contains(PspButtons::START) {
            buttons |= Buttons::START;
        }
        if source.contains(PspButtons::UP) {
            buttons |= Buttons::UP;
        }
        if source.contains(PspButtons::RIGHT) {
            buttons |= Buttons::RIGHT;
        }
        if source.contains(PspButtons::DOWN) {
            buttons |= Buttons::DOWN;
        }
        if source.contains(PspButtons::LEFT) {
            buttons |= Buttons::LEFT;
        }
        if source.contains(PspButtons::LTRIGGER) {
            buttons |= Buttons::L_TRIGGER;
        }
        if source.contains(PspButtons::RTRIGGER) {
            buttons |= Buttons::R_TRIGGER;
        }
        if source.contains(PspButtons::TRIANGLE) {
            buttons |= Buttons::TRIANGLE;
        }
        if source.contains(PspButtons::CIRCLE) {
            buttons |= Buttons::CIRCLE;
        }
        if source.contains(PspButtons::CROSS) {
            buttons |= Buttons::CROSS;
        }
        if source.contains(PspButtons::SQUARE) {
            buttons |= Buttons::SQUARE;
        }

        Ok(RawInput::new(buttons, self.sample.lx, self.sample.ly))
    }
}

unsafe extern "C" fn exit_callback(_count: i32, _arg: i32, _common: *mut c_void) -> i32 {
    LIFECYCLE_EVENTS.fetch_or(LifecycleEvents::EXIT_REQUESTED.bits(), Ordering::Relaxed);
    0
}

unsafe extern "C" fn power_callback(_count: i32, raw: i32, _common: *mut c_void) -> i32 {
    let info = PowerInfo::from_bits_truncate(raw as u32);
    let mut events = LifecycleEvents::NONE;
    if info.intersects(PowerInfo::POWER_SWITCH | PowerInfo::SUSPENDING) {
        events |= LifecycleEvents::SUSPENDED;
    }
    if info.intersects(PowerInfo::RESUMING | PowerInfo::RESUME_COMPLETE) {
        events |= LifecycleEvents::RESUMED;
    }
    LIFECYCLE_EVENTS.fetch_or(events.bits(), Ordering::Relaxed);
    0
}

/// Registered exit and power callbacks. Call [`Lifecycle::poll_events`] from
/// the main loop to dispatch callbacks and obtain pending notifications.
pub struct PspLifecycle {
    exit_callback: SceUid,
    power_callback: SceUid,
    power_slot: i32,
}

impl PspLifecycle {
    pub fn register() -> PlatformResult<Self> {
        if LIFECYCLE_REGISTERED
            .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return Err(invalid_value(Operation::Lifecycle));
        }
        LIFECYCLE_EVENTS.store(0, Ordering::Relaxed);

        // SAFETY: Callback names are static NUL-terminated strings; handlers
        // only publish atomic event bits and never retain the common pointer.
        let power_callback = unsafe {
            sys::sceKernelCreateCallback(
                c"rustcraft_power".to_bytes_with_nul().as_ptr(),
                power_callback,
                core::ptr::null_mut(),
            )
        };
        if power_callback.0 < 0 {
            LIFECYCLE_REGISTERED.store(false, Ordering::Relaxed);
            return Err(backend_error(Operation::Lifecycle, power_callback.0));
        }

        // SAFETY: `power_callback` is a valid callback UID created above.
        let power_slot = unsafe { sys::scePowerRegisterCallback(-1, power_callback) };
        if power_slot < 0 {
            // SAFETY: The callback was created above and has not been retained.
            unsafe { sys::sceKernelDeleteCallback(power_callback) };
            LIFECYCLE_REGISTERED.store(false, Ordering::Relaxed);
            return Err(backend_error(Operation::Lifecycle, power_slot));
        }

        // SAFETY: Callback names are static and the handler only sets an event.
        let exit_callback = unsafe {
            sys::sceKernelCreateCallback(
                c"rustcraft_exit".to_bytes_with_nul().as_ptr(),
                exit_callback,
                core::ptr::null_mut(),
            )
        };
        if exit_callback.0 < 0 {
            // SAFETY: This backend owns the registration and callback UID.
            unsafe {
                sys::scePowerUnregisterCallback(power_slot);
                sys::sceKernelDeleteCallback(power_callback);
            }
            LIFECYCLE_REGISTERED.store(false, Ordering::Relaxed);
            return Err(backend_error(Operation::Lifecycle, exit_callback.0));
        }

        // SAFETY: The callback UID was created above and remains owned here.
        let result = unsafe { sys::sceKernelRegisterExitCallback(exit_callback) };
        if result < 0 {
            // SAFETY: Release the power registration and both callback UIDs.
            unsafe {
                sys::scePowerUnregisterCallback(power_slot);
                sys::sceKernelDeleteCallback(power_callback);
                sys::sceKernelDeleteCallback(exit_callback);
            }
            LIFECYCLE_REGISTERED.store(false, Ordering::Relaxed);
            return Err(backend_error(Operation::Lifecycle, result));
        }

        Ok(Self {
            exit_callback,
            power_callback,
            power_slot,
        })
    }

    /// Callback identifiers are retained for the lifetime of the EBOOT. The
    /// PSP SDK has no user-mode exit-callback unregister API.
    pub const fn callback_ids(&self) -> (SceUid, SceUid, i32) {
        (self.exit_callback, self.power_callback, self.power_slot)
    }
}

impl Lifecycle for PspLifecycle {
    fn poll_events(&mut self) -> PlatformResult<LifecycleEvents> {
        // SAFETY: This explicitly dispatches pending callbacks on the calling
        // main thread; callback bodies only publish atomic bits.
        let result = unsafe { sys::sceKernelCheckCallback() };
        if result < 0 {
            return Err(backend_error(Operation::Lifecycle, result));
        }
        let events = LIFECYCLE_EVENTS.swap(0, Ordering::Relaxed);
        Ok(LifecycleEvents::from_bits_truncate(events))
    }
}

/// Memory Stick storage backend. `flush` synchronizes `ms0:`; the handle
/// argument remains part of the portable contract for file-oriented backends.
pub struct PspStorage;

impl Storage for PspStorage {
    // FAT may return uppercase short names even for lowercase paths.
    fn matches_entry(&self, listed: &[u8], requested: &[u8]) -> bool {
        listed.eq_ignore_ascii_case(requested)
    }

    type File = i32;
    type Directory = i32;

    fn open(&mut self, path: &str, options: OpenOptions) -> PlatformResult<Self::File> {
        if !options.is_valid() {
            return Err(invalid_value(Operation::Open));
        }
        let path = c_path(path, Operation::Open)?;
        let mut flags = if options.read && options.write {
            IoOpenFlags::RD_WR
        } else if options.read {
            IoOpenFlags::RD_ONLY
        } else {
            IoOpenFlags::WR_ONLY
        };
        if options.create {
            flags |= IoOpenFlags::CREAT;
        }
        if options.truncate {
            flags |= IoOpenFlags::TRUNC;
        }
        if options.append {
            flags |= IoOpenFlags::APPEND;
        }

        // SAFETY: `path` is NUL-terminated and flags/permissions follow the SDK.
        let file = unsafe { sys::sceIoOpen(path.as_ptr(), flags, 0o777) };
        if file.0 < 0 {
            Err(backend_error(Operation::Open, file.0))
        } else {
            Ok(file.0)
        }
    }

    fn read(&mut self, file: Self::File, output: &mut [u8]) -> PlatformResult<usize> {
        let size = u32::try_from(output.len()).map_err(|_| invalid_value(Operation::Read))?;
        // SAFETY: output is writable for `size` bytes and file is an open UID.
        let result =
            unsafe { sys::sceIoRead(SceUid(file), output.as_mut_ptr().cast::<c_void>(), size) };
        if result < 0 {
            return Err(backend_error(Operation::Read, result));
        }
        let count = result as usize;
        if count > output.len() {
            return Err(invalid_value(Operation::Read));
        }
        Ok(count)
    }

    fn write(&mut self, file: Self::File, input: &[u8]) -> PlatformResult<usize> {
        // SAFETY: input is readable for its stated length and file is an open UID.
        let result =
            unsafe { sys::sceIoWrite(SceUid(file), input.as_ptr().cast::<c_void>(), input.len()) };
        if result < 0 {
            return Err(backend_error(Operation::Write, result));
        }
        let count = result as usize;
        if count > input.len() {
            return Err(invalid_value(Operation::Write));
        }
        Ok(count)
    }

    fn seek(&mut self, file: Self::File, offset: i64, from: SeekFrom) -> PlatformResult<u64> {
        let whence = match from {
            SeekFrom::Start => IoWhence::Set,
            SeekFrom::Current => IoWhence::Cur,
            SeekFrom::End => IoWhence::End,
        };
        // SAFETY: The file UID and seek origin are valid SDK arguments.
        let position = unsafe { sys::sceIoLseek(SceUid(file), offset, whence) };
        if position < 0 {
            Err(backend_error(Operation::Seek, position as i32))
        } else {
            Ok(position as u64)
        }
    }

    fn flush(&mut self, _file: Self::File) -> PlatformResult<()> {
        // SAFETY: Static device name is NUL-terminated; this requests a device sync.
        let result = unsafe { sys::sceIoSync(MEMORY_STICK_DEVICE.as_ptr(), 0) };
        if result < 0 {
            Err(backend_error(Operation::Flush, result))
        } else {
            Ok(())
        }
    }

    fn close(&mut self, file: Self::File) -> PlatformResult<()> {
        // SAFETY: Close the caller-owned open file descriptor.
        let result = unsafe { sys::sceIoClose(SceUid(file)) };
        if result < 0 {
            Err(backend_error(Operation::Close, result))
        } else {
            Ok(())
        }
    }

    fn open_dir(&mut self, path: &str) -> PlatformResult<Self::Directory> {
        let path = c_path(path, Operation::OpenDirectory)?;
        // SAFETY: `path` is a valid NUL-terminated path buffer.
        let directory = unsafe { sys::sceIoDopen(path.as_ptr()) };
        if directory.0 < 0 {
            Err(backend_error(Operation::OpenDirectory, directory.0))
        } else {
            Ok(directory.0)
        }
    }

    fn read_dir(
        &mut self,
        directory: Self::Directory,
        entry: &mut DirectoryEntry,
    ) -> PlatformResult<bool> {
        // All-zero initialization is valid for the C ABI dirent output buffer.
        // SAFETY: SceIoDirent is a plain C output structure, and the syscall
        // writes it before any fields are read when it returns a positive count.
        let mut dirent: SceIoDirent = unsafe { core::mem::zeroed() };
        // SAFETY: `dirent` is writable and the directory UID is open.
        let result = unsafe { sys::sceIoDread(SceUid(directory), &mut dirent) };
        if result < 0 {
            return Err(backend_error(Operation::ReadDirectory, result));
        }
        if result == 0 {
            return Ok(false);
        }
        let name_len = dirent
            .d_name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(dirent.d_name.len());
        entry.set_name(&dirent.d_name[..name_len])?;
        if dirent.d_stat.st_size < 0 {
            return Err(invalid_value(Operation::ReadDirectory));
        }
        entry.is_directory = dirent.d_stat.st_mode.contains(IoStatMode::IFDIR);
        entry.size_bytes = dirent.d_stat.st_size as u64;
        Ok(true)
    }

    fn close_dir(&mut self, directory: Self::Directory) -> PlatformResult<()> {
        // SAFETY: Close the caller-owned open directory descriptor.
        let result = unsafe { sys::sceIoDclose(SceUid(directory)) };
        if result < 0 {
            Err(backend_error(Operation::CloseDirectory, result))
        } else {
            Ok(())
        }
    }

    fn create_dir(&mut self, path: &str) -> PlatformResult<()> {
        let path = c_path(path, Operation::CreateDirectory)?;
        // SAFETY: `path` is NUL-terminated and mode is a standard permission mask.
        let result = unsafe { sys::sceIoMkdir(path.as_ptr(), 0o777) };
        if result < 0 {
            Err(backend_error(Operation::CreateDirectory, result))
        } else {
            Ok(())
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> PlatformResult<()> {
        let from = c_path(from, Operation::Rename)?;
        let to = c_path(to, Operation::Rename)?;
        // SAFETY: Both path buffers are NUL-terminated.
        let result = unsafe { sys::sceIoRename(from.as_ptr(), to.as_ptr()) };
        if result < 0 {
            Err(backend_error(Operation::Rename, result))
        } else {
            Ok(())
        }
    }

    fn remove_file(&mut self, path: &str) -> PlatformResult<()> {
        let path = c_path(path, Operation::Remove)?;
        // SAFETY: `path` is NUL-terminated and this removes only the named file.
        let result = unsafe { sys::sceIoRemove(path.as_ptr()) };
        if result < 0 {
            Err(backend_error(Operation::Remove, result))
        } else {
            Ok(())
        }
    }
}

/// User partition and embedded eDRAM capacities plus RustCraft's explicit
/// quota ledger. Runtime/SDK heap allocations are not inferred from this ledger.
pub struct PspDiagnostics<'a> {
    heap: &'a HeapAccounting,
}

impl<'a> PspDiagnostics<'a> {
    pub const fn new(heap: &'a HeapAccounting) -> Self {
        Self { heap }
    }
}

impl Diagnostics for PspDiagnostics<'_> {
    fn memory_snapshot(&mut self) -> PlatformResult<MemorySnapshot> {
        // SAFETY: These read-only user-mode queries return the current system
        // free-memory values and the GE's physical eDRAM capacity.
        let free_user_ram = unsafe { sys::sceKernelTotalFreeMemSize() } as u64;
        // SAFETY: Read-only query for the largest contiguous user-memory block.
        let largest_contiguous_user_ram = unsafe { sys::sceKernelMaxFreeMemSize() } as u64;
        // SAFETY: Read-only GE query; returns the physical VRAM/eDRAM capacity.
        let vram_capacity = unsafe { sys::sceGeEdramGetSize() } as u64;
        Ok(MemorySnapshot {
            free_user_ram,
            largest_contiguous_user_ram,
            vram_capacity,
            tracked_heap_bytes: self.heap.current_bytes(),
        })
    }
}
