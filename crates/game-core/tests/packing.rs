use rustcraft_core::blocks::{BlockState, LegacyBlockId};
use rustcraft_core::packing::{
    NibbleArray, NibbleError, PackedBits, PackedBitsError, PackedPalette, PaletteError,
};

#[test]
fn packed_bits_round_trip_across_word_boundaries_for_supported_widths() {
    for bits in [1, 2, 4, 5, 7, 8, 9, 12, 16] {
        let mut packed = PackedBits::new(bits, 130).unwrap();
        let mask = (1_u32 << bits) - 1;
        let expected: Vec<u16> = (0..130)
            .map(|index| ((index * 37 + 3) as u32 & mask) as u16)
            .collect();
        for (index, value) in expected.iter().copied().enumerate() {
            packed.set(index, value).unwrap();
        }
        for (index, value) in expected.iter().copied().enumerate() {
            assert_eq!(
                packed.get(index).unwrap(),
                value,
                "width={bits} index={index}"
            );
        }
    }
}

#[test]
fn packed_bits_reject_invalid_width_index_and_value_without_corrupting_neighbors() {
    assert_eq!(
        PackedBits::new(0, 1).err(),
        Some(PackedBitsError::InvalidBitWidth)
    );
    assert_eq!(
        PackedBits::new(17, 1).err(),
        Some(PackedBitsError::InvalidBitWidth)
    );
    assert_eq!(
        PackedBits::new(16, usize::MAX).err(),
        Some(PackedBitsError::LengthOverflow)
    );

    let mut packed = PackedBits::new(4, 2).unwrap();
    packed.set(0, 5).unwrap();
    packed.set(1, 9).unwrap();
    assert_eq!(packed.set(0, 16), Err(PackedBitsError::ValueOutOfRange));
    assert_eq!(packed.get(0).unwrap(), 5);
    assert_eq!(packed.get(1).unwrap(), 9);
    assert_eq!(packed.get(2), Err(PackedBitsError::IndexOutOfBounds));
}

#[test]
fn palette_round_trips_every_section_index_and_reports_compact_width() {
    let mut states = Vec::with_capacity(4096);
    for index in 0..4096 {
        let id = (index % 17) as u16;
        states.push(BlockState::new(LegacyBlockId::new(id).unwrap(), 0).unwrap());
    }

    let palette = PackedPalette::from_states(&states).unwrap();
    assert_eq!(palette.len(), 4096);
    assert_eq!(palette.palette_len(), 17);
    assert_eq!(palette.bits_per_entry(), 5);
    assert_eq!(palette.packed_bytes(), 2560);
    for (index, expected) in states.iter().copied().enumerate() {
        assert_eq!(palette.get(index).unwrap(), expected, "index={index}");
    }
}

#[test]
fn compact_palette_memory_reports_retained_capacity_after_deduplication() {
    let states: Vec<_> = (0..4096)
        .map(|index| BlockState::from_raw((index % 17) as u16))
        .collect();
    let palette = PackedPalette::from_states(&states).unwrap();

    assert_eq!(palette.palette_len(), 17);
    assert!(palette.memory_bytes() < 4096 * core::mem::size_of::<BlockState>());
    assert!(palette.memory_bytes() >= palette.palette_len() * 2 + palette.packed_bytes());
}

#[test]
fn palette_uses_one_bit_for_uniform_or_two_state_sections_and_checks_indices() {
    let a = BlockState::from_raw(0);
    let b = BlockState::from_raw(1);
    let states = [a, b, a, b, a, b, a, b];
    let palette = PackedPalette::from_states(&states).unwrap();
    assert_eq!(palette.bits_per_entry(), 1);
    assert_eq!(palette.packed_bytes(), 1);
    assert_eq!(palette.get(7), Ok(b));
    assert_eq!(palette.get(8), Err(PaletteError::IndexOutOfBounds));
    let uniform = PackedPalette::from_states(&[a; 16]).unwrap();
    assert_eq!(uniform.bits_per_entry(), 1);
    assert_eq!(uniform.palette_len(), 1);
    assert_eq!(PackedPalette::from_states(&[]), Err(PaletteError::Empty));
}

#[test]
fn nibble_array_uses_low_nibble_for_even_and_high_for_odd_indices() {
    let mut bytes = [0xab, 0xcd, 0xef];
    let mut nibbles = NibbleArray::new(&mut bytes, 6).unwrap();
    assert_eq!(
        (0..6).map(|i| nibbles.get(i).unwrap()).collect::<Vec<_>>(),
        [0xb, 0xa, 0xd, 0xc, 0xf, 0xe]
    );
    nibbles.set(0, 0x2).unwrap();
    nibbles.set(1, 0x7).unwrap();
    assert_eq!(nibbles.get(0), Ok(0x2));
    assert_eq!(nibbles.get(1), Ok(0x7));
    assert_eq!(bytes[0], 0x72);
}

#[test]
fn nibble_array_rejects_short_buffers_bad_values_and_out_of_bounds_indices() {
    assert_eq!(
        NibbleArray::new(&mut [0_u8; 1], 3).err(),
        Some(NibbleError::BufferTooShort)
    );
    let mut bytes = [0xa5];
    let mut nibbles = NibbleArray::new(&mut bytes, 2).unwrap();
    assert_eq!(nibbles.set(0, 16), Err(NibbleError::ValueOutOfRange));
    assert_eq!(nibbles.get(2), Err(NibbleError::IndexOutOfBounds));
    assert_eq!(nibbles.get(0), Ok(5));
}
