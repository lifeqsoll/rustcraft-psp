use rustcraft_save_anvil::{
    CompressionError, CompressionKind, CompressionLimits, compress, decompress,
};

const DOCUMENT: &[u8] = &[10, 0, 0, 0];
const JAVA_GZIP: &[u8] = &[
    0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0, 0, 0, 0xe3, 0x62, 0x60, 0x60, 0, 0, 0x78, 0x3f, 0xf9, 0x4e, 4,
    0, 0, 0,
];
const JAVA_ZLIB: &[u8] = &[0x78, 0x9c, 0xe3, 0x62, 0x60, 0x60, 0, 0, 0, 0x2c, 0, 0x0b];

fn limits(input: usize, output: usize) -> CompressionLimits {
    CompressionLimits {
        max_input_bytes: input,
        max_output_bytes: output,
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

#[test]
fn reads_jdk8_gzip_and_zlib_vectors() {
    assert_eq!(
        decompress(JAVA_GZIP, CompressionKind::Gzip, CompressionLimits::DEFAULT),
        Ok(DOCUMENT.to_vec())
    );
    assert_eq!(
        decompress(JAVA_ZLIB, CompressionKind::Zlib, CompressionLimits::DEFAULT),
        Ok(DOCUMENT.to_vec())
    );
}

#[test]
fn writes_bounded_gzip_and_zlib_streams() {
    for kind in [CompressionKind::Gzip, CompressionKind::Zlib] {
        let encoded = compress(DOCUMENT, kind, CompressionLimits::DEFAULT).unwrap();
        assert_eq!(
            decompress(&encoded, kind, CompressionLimits::DEFAULT).unwrap(),
            DOCUMENT
        );
    }
    assert_eq!(CompressionKind::try_from(1), Ok(CompressionKind::Gzip));
    assert_eq!(CompressionKind::try_from(2), Ok(CompressionKind::Zlib));
    assert_eq!(
        CompressionKind::try_from(3),
        Err(CompressionError::UnsupportedFormat(3))
    );
}

#[test]
fn verifies_gzip_optional_fields_and_concatenated_members() {
    let mut gzip = JAVA_GZIP[..10].to_vec();
    gzip[3] = 0x1e; // FEXTRA | FNAME | FCOMMENT | FHCRC
    gzip.extend_from_slice(&[2, 0, 0xde, 0xad, b'x', 0, b'c', 0]);
    let header_crc = crc32(&gzip) as u16;
    gzip.extend_from_slice(&header_crc.to_le_bytes());
    gzip.extend_from_slice(&JAVA_GZIP[10..]);
    assert_eq!(
        decompress(&gzip, CompressionKind::Gzip, CompressionLimits::DEFAULT).unwrap(),
        DOCUMENT
    );

    let mut concatenated = JAVA_GZIP.to_vec();
    concatenated.extend_from_slice(JAVA_GZIP);
    let mut expected = DOCUMENT.to_vec();
    expected.extend_from_slice(DOCUMENT);
    assert_eq!(
        decompress(
            &concatenated,
            CompressionKind::Gzip,
            CompressionLimits::DEFAULT
        )
        .unwrap(),
        expected
    );
}

#[test]
fn rejects_bad_checksums_truncation_trailing_bytes_and_deflate_dictionary() {
    let mut gzip = JAVA_GZIP.to_vec();
    gzip[19] ^= 1;
    assert_eq!(
        decompress(&gzip, CompressionKind::Gzip, CompressionLimits::DEFAULT),
        Err(CompressionError::ChecksumMismatch)
    );

    let mut zlib = JAVA_ZLIB.to_vec();
    zlib[11] ^= 1;
    assert_eq!(
        decompress(&zlib, CompressionKind::Zlib, CompressionLimits::DEFAULT),
        Err(CompressionError::ChecksumMismatch)
    );

    assert!(
        decompress(
            &JAVA_GZIP[..JAVA_GZIP.len() - 3],
            CompressionKind::Gzip,
            CompressionLimits::DEFAULT
        )
        .is_err()
    );
    let mut trailing = JAVA_ZLIB.to_vec();
    trailing.insert(trailing.len() - 4, 0xaa);
    assert_eq!(
        decompress(&trailing, CompressionKind::Zlib, CompressionLimits::DEFAULT),
        Err(CompressionError::TrailingData)
    );

    let mut dictionary = JAVA_ZLIB.to_vec();
    let header_base = (dictionary[1] & 0xc0) | 0x20;
    let header_without_check = (u16::from(dictionary[0]) << 8) | u16::from(header_base);
    let check = (31 - header_without_check % 31) % 31;
    dictionary[1] = header_base | check as u8;
    assert_eq!(
        decompress(
            &dictionary,
            CompressionKind::Zlib,
            CompressionLimits::DEFAULT
        ),
        Err(CompressionError::DictionaryRequired)
    );
}

#[test]
fn enforces_compressed_input_and_decoded_output_limits() {
    assert_eq!(
        decompress(JAVA_ZLIB, CompressionKind::Zlib, limits(4, 64)),
        Err(CompressionError::InputTooLarge)
    );
    assert_eq!(
        decompress(JAVA_GZIP, CompressionKind::Gzip, limits(64, 3)),
        Err(CompressionError::OutputTooLarge)
    );
    assert_eq!(
        decompress(JAVA_ZLIB, CompressionKind::Zlib, limits(64, DOCUMENT.len())).unwrap(),
        DOCUMENT
    );
    assert_eq!(
        compress(DOCUMENT, CompressionKind::Gzip, limits(3, 64)),
        Err(CompressionError::InputTooLarge)
    );
    assert_eq!(
        compress(DOCUMENT, CompressionKind::Gzip, limits(64, 8)),
        Err(CompressionError::OutputTooLarge)
    );
    assert_eq!(
        compress(DOCUMENT, CompressionKind::Gzip, limits(64, 22)),
        Err(CompressionError::OutputTooLarge)
    );
    assert_eq!(
        compress(DOCUMENT, CompressionKind::Zlib, limits(64, 7)),
        Err(CompressionError::OutputTooLarge)
    );
}

#[test]
fn roundtrips_large_repetitive_and_deterministic_binary_payloads_at_exact_limits() {
    let repetitive = vec![b'R'; 128 * 1024];
    let binary: Vec<u8> = (0..96 * 1024)
        .scan(0x1234_5678u32, |state, _| {
            *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Some((*state >> 24) as u8)
        })
        .collect();

    for input in [repetitive.as_slice(), binary.as_slice()] {
        for kind in [CompressionKind::Gzip, CompressionKind::Zlib] {
            let encode_limits = limits(input.len(), input.len() + 4096);
            let encoded = compress(input, kind, encode_limits).unwrap();
            let decode_limits = limits(encoded.len(), input.len());
            assert_eq!(
                decompress(&encoded, kind, decode_limits).unwrap(),
                input,
                "{kind:?} must preserve all input bytes"
            );
            if input.len() == repetitive.len() {
                assert!(
                    encoded.len() < 1024,
                    "repetitive payload should compress strongly"
                );
            }
            assert_eq!(
                decompress(&encoded, kind, limits(encoded.len(), input.len() - 1)),
                Err(CompressionError::OutputTooLarge)
            );
        }
    }
}
