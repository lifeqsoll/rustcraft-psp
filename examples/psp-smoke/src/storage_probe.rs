#![no_std]
#![no_main]

use rustcraft_platform_api::{
    DirectoryEntry, ErrorKind, OpenOptions, Operation, PlatformError, PlatformResult, SeekFrom,
    Storage, read_exact, write_all,
};
use rustcraft_platform_psp::PspStorage;

psp::module!("psp_storage_probe", 1, 0);

const ROOT: &str = "ms0:/PSP/SAVEDATA";
const DIRECTORY: &str = "ms0:/PSP/SAVEDATA/RCSTOR01";
const TEMP: &str = "ms0:/PSP/SAVEDATA/RCSTOR01/PROBE.TMP";
const PUBLISHED: &str = "ms0:/PSP/SAVEDATA/RCSTOR01/PROBE.BIN";
const PAYLOAD: &[u8] = b"RCSTOR01\nflush-close-rename-flush\n";

fn psp_main() {
    if let Err(error) = psp::callback::setup_exit_callback() {
        psp::dprintln!("Exit callback failed: {:?}", error);
        // SAFETY: this terminates the current diagnostic application.
        unsafe { psp::sys::sceKernelExitGame() };
        return;
    }
    psp::dprintln!("PSP Storage Probe");
    match run(&mut PspStorage) {
        Ok(false) => psp::dprintln!("STORAGE_PUBLISH_PASS"),
        Ok(true) => psp::dprintln!("STORAGE_REOPEN_PASS"),
        Err(error) => psp::dprintln!(
            "STORAGE_FAIL {:?} {:?} {:#x}",
            error.operation,
            error.kind,
            error.code as u32
        ),
    }
    psp::dprintln!("Press HOME to exit.");
    loop {
        // SAFETY: this only delays the current thread until the next display refresh.
        unsafe { psp::sys::sceDisplayWaitVblankStart() };
    }
}

fn run(storage: &mut impl Storage) -> PlatformResult<bool> {
    if !entry_exists(storage, ROOT, b"RCSTOR01")? {
        storage.create_dir(DIRECTORY)?;
    }
    let reopen = entry_exists(storage, DIRECTORY, b"PROBE.BIN")?;
    if !reopen {
        if entry_exists(storage, DIRECTORY, b"PROBE.TMP")? {
            return Err(PlatformError::new(
                Operation::Open,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        let file = storage.open(
            TEMP,
            OpenOptions {
                create: true,
                ..OpenOptions::READ_WRITE
            },
        )?;
        let result = write_all(storage, file, PAYLOAD).and_then(|()| storage.flush(file));
        result.and(storage.close(file))?;
        storage.rename(TEMP, PUBLISHED)?;
        let file = storage.open(PUBLISHED, OpenOptions::READ)?;
        let result = storage.flush(file);
        result.and(storage.close(file))?;
    }

    let file = storage.open(PUBLISHED, OpenOptions::READ)?;
    let result = (|| {
        let mut bytes = [0; PAYLOAD.len()];
        read_exact(storage, file, &mut bytes)?;
        let length = storage.seek(file, 0, SeekFrom::End)?;
        if bytes != PAYLOAD || length != bytes.len() as u64 {
            return Err(PlatformError::new(
                Operation::Read,
                ErrorKind::InvalidValue,
                0,
            ));
        }
        Ok(())
    })();
    result.and(storage.close(file))?;
    Ok(reopen)
}

fn entry_exists(storage: &mut impl Storage, directory: &str, name: &[u8]) -> PlatformResult<bool> {
    let handle = storage.open_dir(directory)?;
    let result = (|| {
        let mut entry = DirectoryEntry::new();
        while storage.read_dir(handle, &mut entry)? {
            if storage.matches_entry(entry.name(), name) {
                return Ok(true);
            }
        }
        Ok(false)
    })();
    let close = storage.close_dir(handle);
    result.and_then(|found| close.map(|()| found))
}
