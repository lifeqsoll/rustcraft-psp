use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

enum SfoValue<'a> {
    String(&'a str),
    Dword(u32),
}

/// Build the PSP homebrew PARAM.SFO fields used by RustCraft's high-memory EBOOT.
pub fn create_param_sfo(title: &str, disc_id: &str) -> Result<Vec<u8>, String> {
    if title.trim().is_empty() || title.contains('\0') || title.len() > 255 {
        return Err("title must be non-empty, contain no NUL, and fit in 255 UTF-8 bytes".into());
    }
    let bytes = disc_id.as_bytes();
    if bytes.len() != 9
        || !bytes[..4].iter().all(u8::is_ascii_uppercase)
        || !bytes[4..].iter().all(u8::is_ascii_digit)
    {
        return Err(
            "disc ID must use the PSP format of four uppercase letters followed by five digits"
                .into(),
        );
    }

    let mut fields = vec![
        ("BOOTABLE", SfoValue::Dword(1)),
        ("CATEGORY", SfoValue::String("MG")),
        ("DISC_ID", SfoValue::String(disc_id)),
        ("DISC_VERSION", SfoValue::String("1.00")),
        ("MEMSIZE", SfoValue::Dword(1)),
        ("PARENTAL_LEVEL", SfoValue::Dword(1)),
        ("PSP_SYSTEM_VER", SfoValue::String("1.00")),
        ("REGION", SfoValue::Dword(0x8000)),
        ("TITLE", SfoValue::String(title)),
    ];
    fields.sort_by_key(|(key, _)| *key);

    let mut key_table = Vec::new();
    let mut value_table = Vec::new();
    let mut entries = Vec::with_capacity(fields.len() * 16);

    for (key, value) in &fields {
        let key_offset = u16::try_from(key_table.len())
            .map_err(|_| "PARAM.SFO key table exceeds its 16-bit offsets".to_owned())?;
        key_table.extend_from_slice(key.as_bytes());
        key_table.push(0);

        let data_offset = u32::try_from(value_table.len())
            .map_err(|_| "PARAM.SFO value table exceeds its 32-bit offsets".to_owned())?;
        let (kind, value_size, total_size) = match value {
            SfoValue::String(text) => {
                let value_size = text.len() + 1;
                let total_size = align_four(value_size)
                    .ok_or_else(|| "PARAM.SFO string size overflow".to_owned())?;
                value_table.extend_from_slice(text.as_bytes());
                value_table.push(0);
                value_table.resize(value_table.len() + total_size - value_size, 0);
                (2u8, value_size, total_size)
            }
            SfoValue::Dword(number) => {
                value_table.extend_from_slice(&number.to_le_bytes());
                (4u8, 4, 4)
            }
        };

        entries.extend_from_slice(&key_offset.to_le_bytes());
        entries.push(4); // Four-byte value alignment.
        entries.push(kind);
        entries.extend_from_slice(
            &u32::try_from(value_size)
                .map_err(|_| "PARAM.SFO value size exceeds 32-bit fields".to_owned())?
                .to_le_bytes(),
        );
        entries.extend_from_slice(
            &u32::try_from(total_size)
                .map_err(|_| "PARAM.SFO padded value size exceeds 32-bit fields".to_owned())?
                .to_le_bytes(),
        );
        entries.extend_from_slice(&data_offset.to_le_bytes());
    }

    let key_table_offset = 20usize
        .checked_add(entries.len())
        .ok_or_else(|| "PARAM.SFO key table offset overflow".to_owned())?;
    let value_table_offset = align_four(
        key_table_offset
            .checked_add(key_table.len())
            .ok_or_else(|| "PARAM.SFO value table offset overflow".to_owned())?,
    )
    .ok_or_else(|| "PARAM.SFO value table offset overflow".to_owned())?;
    let total_len = value_table_offset
        .checked_add(value_table.len())
        .ok_or_else(|| "PARAM.SFO length overflow".to_owned())?;

    let mut sfo = vec![0u8; total_len];
    sfo[..4].copy_from_slice(b"\0PSF");
    sfo[4..8].copy_from_slice(&0x0000_0101u32.to_le_bytes());
    sfo[8..12].copy_from_slice(
        &u32::try_from(key_table_offset)
            .map_err(|_| "PARAM.SFO key table offset exceeds 32-bit fields".to_owned())?
            .to_le_bytes(),
    );
    sfo[12..16].copy_from_slice(
        &u32::try_from(value_table_offset)
            .map_err(|_| "PARAM.SFO value table offset exceeds 32-bit fields".to_owned())?
            .to_le_bytes(),
    );
    sfo[16..20].copy_from_slice(
        &u32::try_from(fields.len())
            .map_err(|_| "PARAM.SFO entry count exceeds 32-bit fields".to_owned())?
            .to_le_bytes(),
    );
    sfo[20..20 + entries.len()].copy_from_slice(&entries);
    sfo[key_table_offset..key_table_offset + key_table.len()].copy_from_slice(&key_table);
    sfo[value_table_offset..].copy_from_slice(&value_table);
    Ok(sfo)
}

/// Package a PRX as a high-memory PSP EBOOT using the selected SDK packer.
/// Existing outputs are preserved; the completed file is published atomically.
pub fn package_psp_eboot(
    prx_path: &Path,
    output_path: &Path,
    title: &str,
    disc_id: &str,
    pack_pbp_path: &Path,
) -> Result<(), String> {
    let sfo = create_param_sfo(title, disc_id)?;
    let prx = prx_path
        .canonicalize()
        .map_err(|error| format!("cannot access PRX {}: {error}", prx_path.display()))?;
    if !prx.is_file() {
        return Err(format!("PRX is not a file: {}", prx.display()));
    }
    if fs::metadata(&prx)
        .map_err(|error| format!("cannot inspect PRX {}: {error}", prx.display()))?
        .len()
        == 0
    {
        return Err(format!("PRX is empty: {}", prx.display()));
    }

    let packer = pack_pbp_path.canonicalize().map_err(|error| {
        format!(
            "cannot access pack-pbp {}: {error}",
            pack_pbp_path.display()
        )
    })?;
    if !packer.is_file() {
        return Err(format!("pack-pbp is not a file: {}", packer.display()));
    }

    let output_name = output_path
        .file_name()
        .ok_or_else(|| "output path must name a file".to_owned())?;
    let output_parent = output_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output_parent = output_parent.canonicalize().map_err(|error| {
        format!(
            "cannot access output directory {}: {error}",
            output_parent.display()
        )
    })?;
    if !output_parent.is_dir() {
        return Err(format!(
            "output parent is not a directory: {}",
            output_parent.display()
        ));
    }
    let output = output_parent.join(output_name);
    if output.exists() {
        return Err(format!(
            "refusing to overwrite existing output {}",
            output.display()
        ));
    }

    let temp_dir = create_temp_directory(&output_parent)?;
    let sfo_path = temp_dir.join("PARAM.SFO");
    let staged_pbp = temp_dir.join("EBOOT.PBP");
    fs::write(&sfo_path, &sfo)
        .map_err(|error| format!("cannot write {}: {error}", sfo_path.display()))?;

    let status = Command::new(&packer)
        .arg(&staged_pbp)
        .arg(&sfo_path)
        .args(["NULL", "NULL", "NULL", "NULL", "NULL"])
        .arg(&prx)
        .arg("NULL")
        .status()
        .map_err(|error| format!("could not run pack-pbp {}: {error}", packer.display()))?;
    if !status.success() {
        return Err(format!(
            "pack-pbp failed with {status}; packaging files retained at {}",
            temp_dir.display()
        ));
    }

    let pbp = fs::read(&staged_pbp)
        .map_err(|error| format!("pack-pbp did not produce {}: {error}", staged_pbp.display()))?;
    verify_pbp_sections(
        &pbp,
        &sfo,
        &fs::read(&prx).map_err(|error| format!("cannot read PRX {}: {error}", prx.display()))?,
    )?;

    fs::hard_link(&staged_pbp, &output).map_err(|error| {
        format!(
            "cannot publish EBOOT {} without overwriting: {error}",
            output.display()
        )
    })?;
    fs::remove_dir_all(&temp_dir).map_err(|error| {
        format!(
            "EBOOT was written, but could not remove {}: {error}",
            temp_dir.display()
        )
    })?;
    Ok(())
}

fn align_four(value: usize) -> Option<usize> {
    value.checked_add(3).map(|value| value & !3)
}

fn create_temp_directory(parent: &Path) -> Result<PathBuf, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("system clock is before Unix epoch: {error}"))?
        .as_nanos();
    for attempt in 0..8u8 {
        let candidate = parent.join(format!(
            ".rustcraft-psp-package-{}-{now}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "cannot create packaging directory {}: {error}",
                    candidate.display()
                ));
            }
        }
    }
    Err(format!(
        "could not allocate unique packaging directory in {}",
        parent.display()
    ))
}

fn verify_pbp_sections(pbp: &[u8], expected_sfo: &[u8], expected_prx: &[u8]) -> Result<(), String> {
    if pbp.len() < 40 || pbp.get(..4) != Some(b"\0PBP") {
        return Err("pack-pbp output has no valid PBP header".into());
    }
    let mut offsets = [0usize; 8];
    let mut previous = 40;
    for (index, offset) in offsets.iter_mut().enumerate() {
        let start = 8 + index * 4;
        let value = u32::from_le_bytes(
            pbp[start..start + 4]
                .try_into()
                .map_err(|_| "PBP header has truncated section offsets".to_owned())?,
        ) as usize;
        if value < previous || value > pbp.len() {
            return Err("PBP section offsets are invalid or out of order".into());
        }
        *offset = value;
        previous = value;
    }
    let sfo_section = &pbp[offsets[0]..offsets[1]];
    let prx_section = &pbp[offsets[6]..offsets[7]];
    if sfo_section != expected_sfo {
        return Err(
            "PBP PARAM.SFO section does not match the generated high-memory metadata".into(),
        );
    }
    if prx_section != expected_prx {
        return Err("PBP DATA.PSP section does not match the input PRX".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::create_param_sfo;

    fn field(sfo: &[u8], wanted: &str) -> Option<(u8, Vec<u8>)> {
        if sfo.get(..4)? != b"\0PSF" || sfo.len() < 20 {
            return None;
        }
        let read_u32 = |offset: usize| {
            Some(u32::from_le_bytes(
                sfo.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        let key_table = read_u32(8)? as usize;
        let value_table = read_u32(12)? as usize;
        let count = read_u32(16)? as usize;
        for index in 0..count {
            let entry = 20 + index * 16;
            let key_offset =
                u16::from_le_bytes(sfo.get(entry..entry + 2)?.try_into().ok()?) as usize;
            let kind = *sfo.get(entry + 3)?;
            let value_size = read_u32(entry + 4)? as usize;
            let data_offset = read_u32(entry + 12)? as usize;
            let key_tail = sfo.get(key_table.checked_add(key_offset)?..)?;
            let key_len = key_tail.iter().position(|byte| *byte == 0)?;
            if &key_tail[..key_len] == wanted.as_bytes() {
                let value_start = value_table.checked_add(data_offset)?;
                let value_end = value_start.checked_add(value_size)?;
                return Some((kind, sfo.get(value_start..value_end)?.to_vec()));
            }
        }
        None
    }

    #[test]
    fn param_sfo_has_high_memory_and_psp_homebrew_fields() {
        let sfo = create_param_sfo("RustCraft PSP", "RCPS00001").expect("valid SFO inputs");
        assert_eq!(
            field(&sfo, "MEMSIZE"),
            Some((4, 1u32.to_le_bytes().to_vec()))
        );
        assert_eq!(
            field(&sfo, "BOOTABLE"),
            Some((4, 1u32.to_le_bytes().to_vec()))
        );
        assert_eq!(field(&sfo, "CATEGORY"), Some((2, b"MG\0".to_vec())));
        assert_eq!(field(&sfo, "DISC_ID"), Some((2, b"RCPS00001\0".to_vec())));
        assert_eq!(field(&sfo, "TITLE"), Some((2, b"RustCraft PSP\0".to_vec())));
    }

    #[test]
    fn param_sfo_rejects_invalid_disc_ids_and_titles() {
        assert!(create_param_sfo("RustCraft PSP", "bad-id").is_err());
        assert!(create_param_sfo("RustCraft PSP", "RCFTCR002").is_err());
        assert!(create_param_sfo("\0invalid", "RCPS00001").is_err());
        assert!(create_param_sfo("   ", "RCPS00001").is_err());
    }
}
