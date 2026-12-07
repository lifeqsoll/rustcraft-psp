//! Bounded gzip/zlib adapters around raw DEFLATE streams.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::convert::TryFrom;
use miniz_oxide::deflate::core::{
    CompressorOxide, TDEFLFlush, TDEFLStatus, compress as deflate,
    create_comp_flags_from_zip_params,
};
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{
    DecompressorOxide, decompress as inflate,
    inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
};

/// Compression identifiers used by legacy Anvil region records.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum CompressionKind {
    Gzip = 1,
    Zlib = 2,
}

impl TryFrom<u8> for CompressionKind {
    type Error = CompressionError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Gzip),
            2 => Ok(Self::Zlib),
            other => Err(CompressionError::UnsupportedFormat(other)),
        }
    }
}

/// Input and decompressed output budgets for save streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompressionLimits {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
}

impl CompressionLimits {
    pub const DEFAULT: Self = Self {
        max_input_bytes: 1024 * 1024,
        max_output_bytes: 8 * 1024 * 1024,
    };
}

impl Default for CompressionLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Errors from bounded legacy gzip and zlib streams.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompressionError {
    InputTooLarge,
    OutputTooLarge,
    Truncated,
    InvalidHeader,
    InvalidData,
    UnsupportedFormat(u8),
    DictionaryRequired,
    ChecksumMismatch,
    TrailingData,
    AllocationFailed,
    LengthOverflow,
}

const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0];
const GZIP_RESERVED_FLAGS: u8 = 0xe0;
const GZIP_HEADER_CRC: u8 = 0x02;
const GZIP_EXTRA: u8 = 0x04;
const GZIP_NAME: u8 = 0x08;
const GZIP_COMMENT: u8 = 0x10;

/// Decompress one complete gzip or zlib stream, rejecting trailing bytes and
/// validating wrapper checksums. Gzip concatenated members are supported.
pub fn decompress(
    input: &[u8],
    kind: CompressionKind,
    limits: CompressionLimits,
) -> Result<Vec<u8>, CompressionError> {
    if input.len() > limits.max_input_bytes {
        return Err(CompressionError::InputTooLarge);
    }
    match kind {
        CompressionKind::Gzip => decompress_gzip(input, limits.max_output_bytes),
        CompressionKind::Zlib => decompress_zlib(input, limits.max_output_bytes),
    }
}

/// Compress one stream with a bounded output buffer. The gzip header uses a
/// deterministic zero timestamp; zlib is the format used for Anvil chunks.
pub fn compress(
    input: &[u8],
    kind: CompressionKind,
    limits: CompressionLimits,
) -> Result<Vec<u8>, CompressionError> {
    compress_at_level(input, kind, limits, 6)
}

/// Compress an Anvil chunk with miniz's fast greedy parser profile.
pub(crate) fn compress_fast(
    input: &[u8],
    kind: CompressionKind,
    limits: CompressionLimits,
) -> Result<Vec<u8>, CompressionError> {
    compress_at_level(input, kind, limits, 1)
}

fn compress_at_level(
    input: &[u8],
    kind: CompressionKind,
    limits: CompressionLimits,
    level: i32,
) -> Result<Vec<u8>, CompressionError> {
    if input.len() > limits.max_input_bytes {
        return Err(CompressionError::InputTooLarge);
    }
    let wrapper_bytes = match kind {
        CompressionKind::Gzip => 18,
        CompressionKind::Zlib => 0,
    };
    let output_cap = deflate_bound(input.len())?
        .checked_add(wrapper_bytes)
        .ok_or(CompressionError::LengthOverflow)?
        .min(limits.max_output_bytes);
    if output_cap < wrapper_bytes {
        return Err(CompressionError::OutputTooLarge);
    }

    let mut output = Vec::new();
    output
        .try_reserve_exact(output_cap)
        .map_err(|_| CompressionError::AllocationFailed)?;
    output.resize(output_cap, 0);

    let gzip = kind == CompressionKind::Gzip;
    let deflate_start = if gzip {
        output[..GZIP_HEADER.len()].copy_from_slice(&GZIP_HEADER);
        GZIP_HEADER.len()
    } else {
        0
    };
    let window_bits = if gzip { 0 } else { 15 };
    let flags = create_comp_flags_from_zip_params(level, window_bits, 0);
    let mut compressor = Box::new(CompressorOxide::new(flags));
    let mut input_offset = 0usize;
    let mut output_offset = deflate_start;
    loop {
        let current_deflate_end = output
            .len()
            .checked_sub(if gzip { 8 } else { 0 })
            .ok_or(CompressionError::OutputTooLarge)?;
        let (status, bytes_read, bytes_written) = deflate(
            &mut compressor,
            &input[input_offset..],
            &mut output[output_offset..current_deflate_end],
            TDEFLFlush::Finish,
        );
        input_offset = input_offset
            .checked_add(bytes_read)
            .ok_or(CompressionError::LengthOverflow)?;
        output_offset = output_offset
            .checked_add(bytes_written)
            .ok_or(CompressionError::LengthOverflow)?;
        if input_offset > input.len() {
            return Err(CompressionError::InvalidData);
        }

        match status {
            TDEFLStatus::Done => break,
            TDEFLStatus::Okay => {
                let remaining = current_deflate_end.saturating_sub(output_offset);
                if remaining < 30 {
                    let current_len = output.len();
                    let doubled = current_len.saturating_mul(2);
                    let next_len = doubled
                        .max(current_len.saturating_add(1))
                        .min(limits.max_output_bytes);
                    if next_len > current_len {
                        output
                            .try_reserve_exact(next_len - current_len)
                            .map_err(|_| CompressionError::AllocationFailed)?;
                        output.resize(next_len, 0);
                    } else if remaining == 0 {
                        return Err(CompressionError::OutputTooLarge);
                    }
                }
                if bytes_read == 0 && bytes_written == 0 {
                    let grew = output.len()
                        > current_deflate_end
                            .checked_add(if gzip { 8 } else { 0 })
                            .ok_or(CompressionError::LengthOverflow)?;
                    if !grew {
                        return Err(CompressionError::OutputTooLarge);
                    }
                }
            }
            TDEFLStatus::PutBufFailed => return Err(CompressionError::OutputTooLarge),
            TDEFLStatus::BadParam => return Err(CompressionError::InvalidData),
        }
    }
    if input_offset != input.len() {
        return Err(CompressionError::InvalidData);
    }

    let final_len = if gzip {
        let trailer = output_offset;
        output[trailer..trailer + 4].copy_from_slice(&crc32(input).to_le_bytes());
        output[trailer + 4..trailer + 8].copy_from_slice(&(input.len() as u32).to_le_bytes());
        trailer + 8
    } else {
        output_offset
    };
    if final_len > limits.max_output_bytes {
        return Err(CompressionError::OutputTooLarge);
    }
    output.truncate(final_len);
    Ok(output)
}

fn decompress_zlib(input: &[u8], max_output: usize) -> Result<Vec<u8>, CompressionError> {
    if input.len() < 6 {
        return Err(CompressionError::Truncated);
    }
    let cmf = input[0];
    let flg = input[1];
    if cmf & 0x0f != 8 || cmf >> 4 > 7 || (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(CompressionError::InvalidHeader);
    }
    if flg & 0x20 != 0 {
        return Err(CompressionError::DictionaryRequired);
    }

    let deflate_data = &input[2..input.len() - 4];
    let (output, consumed) = inflate_raw(deflate_data, max_output)?;
    if consumed != deflate_data.len() {
        return Err(CompressionError::TrailingData);
    }
    let expected = u32::from_be_bytes([
        input[input.len() - 4],
        input[input.len() - 3],
        input[input.len() - 2],
        input[input.len() - 1],
    ]);
    if adler32(&output) != expected {
        return Err(CompressionError::ChecksumMismatch);
    }
    Ok(output)
}

fn decompress_gzip(input: &[u8], max_output: usize) -> Result<Vec<u8>, CompressionError> {
    if input.is_empty() {
        return Err(CompressionError::Truncated);
    }
    let mut cursor = 0usize;
    let mut combined = Vec::new();
    loop {
        let deflate_start = parse_gzip_header(input, cursor)?;
        let remaining_budget = max_output
            .checked_sub(combined.len())
            .ok_or(CompressionError::OutputTooLarge)?;
        let (member, consumed) = inflate_raw(&input[deflate_start..], remaining_budget)?;
        let trailer = deflate_start
            .checked_add(consumed)
            .ok_or(CompressionError::LengthOverflow)?;
        let trailer_end = trailer
            .checked_add(8)
            .ok_or(CompressionError::LengthOverflow)?;
        let trailer_bytes = input
            .get(trailer..trailer_end)
            .ok_or(CompressionError::Truncated)?;
        let expected_crc = u32::from_le_bytes([
            trailer_bytes[0],
            trailer_bytes[1],
            trailer_bytes[2],
            trailer_bytes[3],
        ]);
        let expected_size = u32::from_le_bytes([
            trailer_bytes[4],
            trailer_bytes[5],
            trailer_bytes[6],
            trailer_bytes[7],
        ]);
        if crc32(&member) != expected_crc || member.len() as u32 != expected_size {
            return Err(CompressionError::ChecksumMismatch);
        }
        combined
            .try_reserve(member.len())
            .map_err(|_| CompressionError::AllocationFailed)?;
        combined.extend_from_slice(&member);
        cursor = trailer_end;
        if cursor == input.len() {
            return Ok(combined);
        }
        if cursor > input.len() {
            return Err(CompressionError::Truncated);
        }
    }
}

fn parse_gzip_header(input: &[u8], start: usize) -> Result<usize, CompressionError> {
    let fixed_end = start
        .checked_add(GZIP_HEADER.len())
        .ok_or(CompressionError::LengthOverflow)?;
    let header = input
        .get(start..fixed_end)
        .ok_or(CompressionError::Truncated)?;
    if header[0..3] != GZIP_HEADER[0..3] || header[3] & GZIP_RESERVED_FLAGS != 0 {
        return Err(CompressionError::InvalidHeader);
    }
    let flags = header[3];
    let mut cursor = fixed_end;
    if flags & GZIP_EXTRA != 0 {
        let size_end = cursor
            .checked_add(2)
            .ok_or(CompressionError::LengthOverflow)?;
        let size_bytes = input
            .get(cursor..size_end)
            .ok_or(CompressionError::Truncated)?;
        let extra_len = usize::from(u16::from_le_bytes([size_bytes[0], size_bytes[1]]));
        cursor = size_end
            .checked_add(extra_len)
            .ok_or(CompressionError::LengthOverflow)?;
        if cursor > input.len() {
            return Err(CompressionError::Truncated);
        }
    }
    if flags & GZIP_NAME != 0 {
        cursor = skip_zero_terminated(input, cursor)?;
    }
    if flags & GZIP_COMMENT != 0 {
        cursor = skip_zero_terminated(input, cursor)?;
    }
    if flags & GZIP_HEADER_CRC != 0 {
        let crc_end = cursor
            .checked_add(2)
            .ok_or(CompressionError::LengthOverflow)?;
        let crc_bytes = input
            .get(cursor..crc_end)
            .ok_or(CompressionError::Truncated)?;
        let expected = u16::from_le_bytes([crc_bytes[0], crc_bytes[1]]);
        if crc32(&input[start..cursor]) as u16 != expected {
            return Err(CompressionError::ChecksumMismatch);
        }
        cursor = crc_end;
    }
    Ok(cursor)
}

fn skip_zero_terminated(input: &[u8], start: usize) -> Result<usize, CompressionError> {
    let tail = input.get(start..).ok_or(CompressionError::Truncated)?;
    let length = tail
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(CompressionError::Truncated)?;
    start
        .checked_add(length + 1)
        .ok_or(CompressionError::LengthOverflow)
}

fn inflate_raw(input: &[u8], max_output: usize) -> Result<(Vec<u8>, usize), CompressionError> {
    let work_limit = max_output.saturating_add(1);
    let initial_len = input.len().saturating_mul(2).max(1).min(work_limit.max(1));
    let mut output = Vec::new();
    output
        .try_reserve_exact(initial_len)
        .map_err(|_| CompressionError::AllocationFailed)?;
    output.resize(initial_len, 0);
    let mut decompressor = Box::new(DecompressorOxide::default());
    let mut output_len = 0usize;
    let mut input_len = 0usize;

    loop {
        let remaining = input
            .get(input_len..)
            .ok_or(CompressionError::InvalidData)?;
        let (status, consumed, written) = inflate(
            &mut decompressor,
            remaining,
            &mut output,
            output_len,
            TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
        );
        if consumed > remaining.len() || written > output.len().saturating_sub(output_len) {
            return Err(CompressionError::InvalidData);
        }
        input_len += consumed;
        output_len += written;
        if output_len > max_output {
            return Err(CompressionError::OutputTooLarge);
        }

        if status == TINFLStatus::Done {
            output.truncate(output_len);
            return Ok((output, input_len));
        }
        if status == TINFLStatus::HasMoreOutput {
            if output_len >= work_limit {
                return Err(CompressionError::OutputTooLarge);
            }
            let doubled = output.len().saturating_mul(2);
            let next_len = doubled
                .max(output.len().saturating_add(1))
                .min(work_limit.max(1));
            if next_len <= output.len() {
                return Err(CompressionError::OutputTooLarge);
            }
            output
                .try_reserve_exact(next_len - output.len())
                .map_err(|_| CompressionError::AllocationFailed)?;
            output.resize(next_len, 0);
            continue;
        }
        if status == TINFLStatus::NeedsMoreInput || status == TINFLStatus::FailedCannotMakeProgress
        {
            return Err(CompressionError::Truncated);
        }
        return Err(CompressionError::InvalidData);
    }
}

fn deflate_bound(input_len: usize) -> Result<usize, CompressionError> {
    let block_count = input_len
        .checked_add(16_382)
        .ok_or(CompressionError::LengthOverflow)?
        / 16_383;
    input_len
        .checked_add(
            block_count
                .checked_mul(5)
                .ok_or(CompressionError::LengthOverflow)?,
        )
        .and_then(|length| length.checked_add(64))
        .ok_or(CompressionError::LengthOverflow)
}

fn adler32(bytes: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (mut a, mut b) = (1u32, 0u32);
    for byte in bytes {
        a = (a + u32::from(*byte)) % MODULUS;
        b = (b + a) % MODULUS;
    }
    (b << 16) | a
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::{CompressionKind, CompressionLimits, compress, compress_fast, decompress};

    #[test]
    fn fast_zlib_profile_is_distinct_and_round_trips() {
        let input = (0..131_072)
            .map(|index| ((index / 251) ^ (index % 37)) as u8)
            .collect::<Vec<_>>();

        let balanced = compress(&input, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();
        let fast =
            compress_fast(&input, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap();

        assert_ne!(
            fast, balanced,
            "the fast profile must select its own deflate strategy"
        );
        assert_eq!(
            decompress(&fast, CompressionKind::Zlib, CompressionLimits::DEFAULT).unwrap(),
            input
        );
    }
}
