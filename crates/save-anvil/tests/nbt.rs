extern crate alloc;

use rustcraft_save_anvil::{
    NamedTag, NbtError, NbtLimits, NbtString, Tag, TagType, decode, encode,
};

fn name(value: &str) -> NbtString {
    NbtString::from_utf8(value)
}

#[test]
fn parses_and_writes_a_known_big_endian_compound_fixture() {
    let bytes = [
        0x0a, 0, 0, // root compound with an empty name
        0x03, 0, 1, b'x', 0, 0, 0, 42, // named int x=42
        0,  // compound end
    ];

    let document = decode(&bytes, NbtLimits::DEFAULT).unwrap();
    assert_eq!(document.name, NbtString::default());
    assert_eq!(
        document.payload,
        Tag::Compound(alloc::vec![NamedTag::new(name("x"), Tag::Int(42))])
    );
    assert_eq!(encode(&document, NbtLimits::DEFAULT).unwrap(), bytes);
}

#[test]
fn roundtrips_every_historical_tag_family_without_modern_long_array() {
    let payloads = [
        Tag::Byte(-1),
        Tag::Short(-2),
        Tag::Int(-3),
        Tag::Long(-4),
        Tag::Float(1.5),
        Tag::Double(-2.25),
        Tag::ByteArray(alloc::vec![0, 0x80, 0xff]),
        Tag::String(NbtString::from_utf8("hello")),
        Tag::List {
            element_type: TagType::Int,
            values: alloc::vec![Tag::Int(1), Tag::Int(2)],
        },
        Tag::List {
            element_type: TagType::End,
            values: alloc::vec![],
        },
        Tag::Compound(alloc::vec![NamedTag::new(name("inside"), Tag::Byte(7))]),
        Tag::IntArray(alloc::vec![0x1234_5678, -1]),
    ];

    for payload in payloads {
        let document = NamedTag::new(NbtString::default(), payload);
        let encoded = encode(&document, NbtLimits::DEFAULT).unwrap();
        assert_eq!(decode(&encoded, NbtLimits::DEFAULT).unwrap(), document);
    }
}

#[test]
fn modified_utf8_preserves_nul_and_java_surrogate_pairs() {
    let value = NbtString::from_utf16(alloc::vec![0, 0x0041, 0xd83d, 0xde03]);
    let document = NamedTag::new(NbtString::default(), Tag::String(value.clone()));
    let encoded = encode(&document, NbtLimits::DEFAULT).unwrap();
    assert_eq!(
        encoded,
        [
            8, 0, 0, 0, 9, 0xc0, 0x80, 0x41, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x83,
        ]
    );
    assert_eq!(decode(&encoded, NbtLimits::DEFAULT).unwrap(), document);

    let boundaries = NbtString::from_utf16(alloc::vec![0x007f, 0x0080, 0x07ff, 0x0800, 0xffff]);
    let document = NamedTag::new(NbtString::default(), Tag::String(boundaries));
    assert_eq!(
        encode(&document, NbtLimits::DEFAULT).unwrap(),
        [
            8, 0, 0, 0, 11, 0x7f, 0xc2, 0x80, 0xdf, 0xbf, 0xe0, 0xa0, 0x80, 0xef, 0xbf, 0xbf,
        ]
    );
    assert_eq!(
        decode(&[8, 0, 0, 0, 1, 0], NbtLimits::DEFAULT)
            .unwrap()
            .payload,
        Tag::String(NbtString::from_utf16(alloc::vec![0]))
    );
}

#[test]
fn malformed_modified_utf8_and_unpaired_units_are_handled_without_loss() {
    let isolated_surrogate = NbtString::from_utf16(alloc::vec![0xd800]);
    let document = NamedTag::new(NbtString::default(), Tag::String(isolated_surrogate));
    let encoded = encode(&document, NbtLimits::DEFAULT).unwrap();
    assert_eq!(decode(&encoded, NbtLimits::DEFAULT).unwrap(), document);

    // Root string with a two-byte sequence whose continuation byte is invalid.
    let malformed = [8, 0, 0, 0, 2, 0xc2, 0x20];
    assert_eq!(
        decode(&malformed, NbtLimits::DEFAULT),
        Err(NbtError::InvalidModifiedUtf8)
    );
}

#[test]
fn modified_utf8_decoder_matches_legacy_java_overlong_read_behavior() {
    // The 1.5.2 NbtString bytecode calls DataInput.readUTF. JDK 8 accepts these
    // overlong forms, then writeUTF emits their canonical modified UTF-8 bytes.
    let overlong_ascii = [8, 0, 0, 0, 2, 0xc1, 0x81];
    let document = decode(&overlong_ascii, NbtLimits::DEFAULT).unwrap();
    assert_eq!(document.payload, Tag::String(NbtString::from_utf8("A")));
    assert_eq!(
        encode(&document, NbtLimits::DEFAULT).unwrap(),
        [8, 0, 0, 0, 1, b'A']
    );

    let overlong_nul = [8, 0, 0, 0, 3, 0xe0, 0x80, 0x80];
    let document = decode(&overlong_nul, NbtLimits::DEFAULT).unwrap();
    assert_eq!(
        document.payload,
        Tag::String(NbtString::from_utf16(alloc::vec![0]))
    );
    assert_eq!(
        encode(&document, NbtLimits::DEFAULT).unwrap(),
        [8, 0, 0, 0, 2, 0xc0, 0x80]
    );
}

#[test]
fn rejects_unknown_and_modern_tag_ids() {
    for tag_id in [12, 255] {
        assert!(matches!(
            decode(&[tag_id, 0, 0], NbtLimits::DEFAULT),
            Err(NbtError::UnsupportedTag(value)) if value == tag_id
        ));
    }
    assert_eq!(
        decode(&[0], NbtLimits::DEFAULT),
        Err(NbtError::InvalidRootTag)
    );
}

#[test]
fn rejects_negative_lengths_truncation_and_trailing_bytes() {
    let negative_list = [9, 0, 0, 1, 0xff, 0xff, 0xff, 0xff];
    assert_eq!(
        decode(&negative_list, NbtLimits::DEFAULT),
        Err(NbtError::NegativeLength)
    );

    let truncated_int = [3, 0, 0, 0, 0, 0];
    assert_eq!(
        decode(&truncated_int, NbtLimits::DEFAULT),
        Err(NbtError::Truncated)
    );

    let trailing = [10, 0, 0, 0, 0];
    assert_eq!(
        decode(&trailing, NbtLimits::DEFAULT),
        Err(NbtError::TrailingData)
    );
}

#[test]
fn enforces_depth_node_and_byte_budgets() {
    let nested = NamedTag::new(
        NbtString::default(),
        Tag::Compound(alloc::vec![NamedTag::new(
            name("nested"),
            Tag::Compound(alloc::vec![NamedTag::new(name("value"), Tag::Int(1))]),
        )]),
    );
    let bytes = encode(&nested, NbtLimits::DEFAULT).unwrap();

    let mut limits = NbtLimits::DEFAULT;
    limits.max_depth = 1;
    assert_eq!(decode(&bytes, limits), Err(NbtError::DepthLimitExceeded));

    let simple = NamedTag::new(NbtString::default(), Tag::Int(1));
    let mut limits = NbtLimits::DEFAULT;
    limits.max_nodes = 0;
    assert_eq!(encode(&simple, limits), Err(NbtError::NodeLimitExceeded));

    let mut limits = NbtLimits::DEFAULT;
    limits.max_input_bytes = bytes.len() - 1;
    assert_eq!(decode(&bytes, limits), Err(NbtError::InputTooLarge));

    let mut limits = NbtLimits::DEFAULT;
    limits.max_output_bytes = 5;
    assert_eq!(encode(&simple, limits), Err(NbtError::OutputTooLarge));
}

#[test]
fn enforces_collection_and_modified_utf8_length_caps() {
    let byte_array = [7, 0, 0, 0, 0, 0, 3, 1, 2, 3];
    let mut limits = NbtLimits::DEFAULT;
    limits.max_collection_len = 2;
    assert_eq!(
        decode(&byte_array, limits),
        Err(NbtError::CollectionTooLarge)
    );

    let string = [8, 0, 0, 0, 2, b'a', b'b'];
    let mut limits = NbtLimits::DEFAULT;
    limits.max_string_bytes = 1;
    assert_eq!(decode(&string, limits), Err(NbtError::StringTooLong));

    let string_document = NamedTag::new(NbtString::default(), Tag::String(name("ab")));
    assert_eq!(
        encode(&string_document, limits),
        Err(NbtError::StringTooLong)
    );

    let document = NamedTag::new(NbtString::default(), Tag::ByteArray(alloc::vec![1, 2, 3]));
    let mut limits = NbtLimits::DEFAULT;
    limits.max_collection_len = 2;
    assert_eq!(encode(&document, limits), Err(NbtError::CollectionTooLarge));
}

#[test]
fn encoding_rejects_mixed_type_lists_and_root_end_tags() {
    let mixed = NamedTag::new(
        NbtString::default(),
        Tag::List {
            element_type: TagType::Int,
            values: alloc::vec![Tag::Byte(1)],
        },
    );
    assert_eq!(
        encode(&mixed, NbtLimits::DEFAULT),
        Err(NbtError::ListTypeMismatch)
    );

    let end = NamedTag::new(NbtString::default(), Tag::End);
    assert_eq!(
        encode(&end, NbtLimits::DEFAULT),
        Err(NbtError::InvalidRootTag)
    );
}
