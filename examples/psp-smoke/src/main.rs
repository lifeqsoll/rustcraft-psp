#![no_std]
#![no_main]

psp::module!("rustcraft_smoke", 1, 0);

use rustcraft_platform_api::{
    Clock, Diagnostics, DirectoryEntry, ErrorKind, HeapAccounting, InputTracker, Lifecycle,
    LifecycleEvents, MonotonicClock, OpenOptions, Operation, PlatformError, PlatformResult,
    SeekFrom, Storage, read_exact, write_all,
};
use rustcraft_platform_psp::{PspClock, PspDiagnostics, PspInput, PspLifecycle, PspStorage};

const DIAGNOSTIC_DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A03";
const TEMP_FILE: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A03/platform-probe.tmp";
const FINAL_FILE: &str = "ms0:/PSP/SAVEDATA/RUSTCRAFT_A03/platform-probe.bin";
const FINAL_NAME: &[u8] = b"platform-probe.bin";
const PROBE: &[u8] = b"RustCraft PSP A03 storage probe\n";
const PASS_MARKER: &[u8] = b"A03_DIAGNOSTIC_PASS\n";
const RUN_WINDOW_MICROS: u64 = 3_000_000;

fn psp_main() {
    psp::dprintln!("RustCraft PSP A03 diagnostic start");
    match run_diagnostic() {
        Ok(()) => psp::dprintln!("A03_DIAGNOSTIC_PASS"),
        Err(error) => psp::dprintln!(
            "A03_DIAGNOSTIC_FAIL operation={:?} kind={:?} code={:#x}",
            error.operation,
            error.kind,
            error.code as u32
        ),
    }
    // The diagnostic is intentionally finite so PPSSPP can run it unattended.
    // The registered HOME callback is handled during the same loop and also
    // reaches the explicit flush/close path before the EBOOT exits.
    unsafe { psp::sys::sceKernelExitGame() };
}

fn run_diagnostic() -> PlatformResult<()> {
    let mut storage = PspStorage;
    let heap = HeapAccounting::new(8 * 1024 * 1024);
    let mut diagnostics = PspDiagnostics::new(&heap);
    let memory = diagnostics.memory_snapshot()?;
    psp::dprintln!(
        "A03_MEMORY free_ram={} largest_ram={} vram={} managed_heap={}",
        memory.free_user_ram,
        memory.largest_contiguous_user_ram,
        memory.vram_capacity,
        memory.tracked_heap_bytes
    );

    let mut clock = MonotonicClock::new(PspClock);
    let started = clock.now_micros()?;
    let mut input = InputTracker::new(PspInput::initialize()?);
    let mut lifecycle = PspLifecycle::register()?;

    if storage.open_dir(DIAGNOSTIC_DIRECTORY).is_err() {
        storage.create_dir(DIAGNOSTIC_DIRECTORY)?;
    }
    let directory = storage.open_dir(DIAGNOSTIC_DIRECTORY)?;
    storage.close_dir(directory)?;
    remove_if_present(&mut storage, TEMP_FILE)?;
    remove_if_present(&mut storage, FINAL_FILE)?;

    let file = storage.open(
        TEMP_FILE,
        OpenOptions {
            create: true,
            truncate: true,
            ..OpenOptions::READ_WRITE
        },
    )?;
    let setup_result = (|| {
        write_all(&mut storage, file, PROBE)?;
        let mut memory_record = [0; 32];
        for (chunk, value) in memory_record.chunks_exact_mut(8).zip([
            memory.free_user_ram,
            memory.largest_contiguous_user_ram,
            memory.vram_capacity,
            memory.tracked_heap_bytes,
        ]) {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        write_all(&mut storage, file, &memory_record)?;
        storage.seek(file, 0, SeekFrom::Start)?;
        let mut readback = [0; PROBE.len()];
        read_exact(&mut storage, file, &mut readback)?;
        if readback != PROBE {
            return Err(PlatformError::new(
                Operation::Read,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        storage.flush(file)
    })();
    if let Err(error) = setup_result {
        let _ = storage.close(file);
        return Err(error);
    }
    storage.close(file)?;
    storage.rename(TEMP_FILE, FINAL_FILE)?;

    let directory = storage.open_dir(DIAGNOSTIC_DIRECTORY)?;
    let listing_result = (|| {
        let mut found = false;
        let mut entry = DirectoryEntry::default();
        loop {
            if !storage.read_dir(directory, &mut entry)? {
                break;
            }
            if entry.name() == FINAL_NAME {
                if entry.is_directory || entry.size_bytes != (PROBE.len() + 32) as u64 {
                    return Err(PlatformError::new(
                        Operation::ReadDirectory,
                        ErrorKind::InvalidValue,
                        0,
                    ));
                }
                found = true;
            }
        }
        Ok(found)
    })();
    let close_directory_result = storage.close_dir(directory);
    let found = listing_result?;
    close_directory_result?;
    if !found {
        return Err(PlatformError::new(
            Operation::ReadDirectory,
            ErrorKind::InvalidValue,
            0,
        ));
    }

    let file = storage.open(FINAL_FILE, OpenOptions::READ_WRITE)?;
    let renamed_file_result = (|| {
        storage.seek(file, 0, SeekFrom::Start)?;
        let mut readback = [0; PROBE.len()];
        read_exact(&mut storage, file, &mut readback)?;
        if readback != PROBE {
            return Err(PlatformError::new(
                Operation::Read,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        let end = storage.seek(file, 0, SeekFrom::End)?;
        if end != (PROBE.len() + 32) as u64 {
            return Err(PlatformError::new(
                Operation::Seek,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        Ok(())
    })();
    if let Err(error) = renamed_file_result {
        let _ = storage.close(file);
        return Err(error);
    }
    psp::dprintln!("A03_STORAGE_PASS read_write_seek_flush_directory_rename");

    let lifecycle_result = (|| {
        loop {
            let events = lifecycle.poll_events()?;
            if events.contains(LifecycleEvents::SUSPENDED) {
                storage.flush(file)?;
                psp::dprintln!("A03_LIFECYCLE_SUSPEND_FLUSHED");
            }
            if events.contains(LifecycleEvents::RESUMED) {
                psp::dprintln!("A03_LIFECYCLE_RESUMED");
            }
            if events.contains(LifecycleEvents::EXIT_REQUESTED) {
                psp::dprintln!("A03_LIFECYCLE_EXIT_REQUESTED");
                break;
            }

            let state = input.sample()?;
            if !state.pressed.is_empty() || !state.released.is_empty() {
                psp::dprintln!(
                    "A03_INPUT held={:#x} pressed={:#x} released={:#x} analog=({}, {})",
                    state.held.bits(),
                    state.pressed.bits(),
                    state.released.bits(),
                    state.analog_x,
                    state.analog_y
                );
            }

            let now = clock.now_micros()?;
            if now.saturating_sub(started) >= RUN_WINDOW_MICROS {
                break;
            }
            // SAFETY: Wait briefly while keeping callback dispatch enabled.
            let delay = unsafe { psp::sys::sceKernelDelayThreadCB(16_000) };
            if delay < 0 {
                return Err(PlatformError::new(
                    Operation::Lifecycle,
                    ErrorKind::Backend,
                    delay,
                ));
            }
        }
        Ok(())
    })();

    let completion_result = lifecycle_result.and_then(|()| {
        storage.seek(file, 0, SeekFrom::End)?;
        write_all(&mut storage, file, PASS_MARKER)
    });
    let flush_result = storage.flush(file);
    let close_result = storage.close(file);
    completion_result?;
    flush_result?;
    close_result?;
    Ok(())
}

fn remove_if_present(storage: &mut PspStorage, path: &str) -> PlatformResult<()> {
    if let Ok(file) = storage.open(path, OpenOptions::READ) {
        storage.close(file)?;
        storage.remove_file(path)?;
    }
    Ok(())
}
