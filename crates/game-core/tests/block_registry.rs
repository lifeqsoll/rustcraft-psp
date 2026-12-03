use rustcraft_core::blocks::{
    BlockDefinition, BlockRegistry, BlockRegistryError, BlockState, BlockStateError, BlockTypeId,
    LegacyBlockId,
};

#[test]
fn block_state_packs_twelve_bit_legacy_id_and_four_bit_metadata() {
    let id = LegacyBlockId::new(0x0abc).unwrap();
    let state = BlockState::new(id, 0x0d).unwrap();
    assert_eq!(state.raw(), 0xdabc);
    assert_eq!(state.legacy_id(), id);
    assert_eq!(state.metadata(), 0x0d);
    assert_eq!(BlockState::from_raw(0xffff).legacy_id().raw(), 0x0fff);
    assert_eq!(BlockState::from_raw(0xffff).metadata(), 0x0f);
}

#[test]
fn block_state_rejects_values_outside_legacy_field_widths() {
    assert_eq!(
        LegacyBlockId::new(4096),
        Err(BlockStateError::LegacyIdOutOfRange)
    );
    assert_eq!(
        BlockState::new(LegacyBlockId::new(1).unwrap(), 16),
        Err(BlockStateError::MetadataOutOfRange)
    );
}

#[test]
fn registry_resolves_valid_states_and_rejects_unknown_or_unsupported_states() {
    let definitions = [BlockDefinition::new(
        BlockTypeId::new(7),
        LegacyBlockId::new(1).unwrap(),
        0b11,
    )];
    let registry = BlockRegistry::new(&definitions).unwrap();

    let variant = BlockState::new(LegacyBlockId::new(1).unwrap(), 1).unwrap();
    assert_eq!(
        registry.resolve(variant).unwrap().internal_id(),
        BlockTypeId::new(7)
    );

    let unknown = BlockState::new(LegacyBlockId::new(2).unwrap(), 0).unwrap();
    assert_eq!(
        registry.resolve(unknown),
        Err(BlockRegistryError::UnknownLegacyId)
    );
    let invalid_metadata = BlockState::new(LegacyBlockId::new(1).unwrap(), 2).unwrap();
    assert_eq!(
        registry.resolve(invalid_metadata),
        Err(BlockRegistryError::UnsupportedMetadata)
    );
}

#[test]
fn registry_rejects_duplicate_ids_and_definitions_missing_metadata_zero() {
    let duplicate_internal = [
        BlockDefinition::new(BlockTypeId::new(7), LegacyBlockId::new(1).unwrap(), 1),
        BlockDefinition::new(BlockTypeId::new(7), LegacyBlockId::new(2).unwrap(), 1),
    ];
    assert_eq!(
        BlockRegistry::new(&duplicate_internal).err(),
        Some(BlockRegistryError::DuplicateInternalId)
    );

    let duplicate_legacy = [
        BlockDefinition::new(BlockTypeId::new(7), LegacyBlockId::new(1).unwrap(), 1),
        BlockDefinition::new(BlockTypeId::new(8), LegacyBlockId::new(1).unwrap(), 1),
    ];
    assert_eq!(
        BlockRegistry::new(&duplicate_legacy).err(),
        Some(BlockRegistryError::DuplicateLegacyId)
    );

    let missing_default = [BlockDefinition::new(
        BlockTypeId::new(9),
        LegacyBlockId::new(3).unwrap(),
        0b10,
    )];
    assert_eq!(
        BlockRegistry::new(&missing_default).err(),
        Some(BlockRegistryError::MissingMetadataZero)
    );
}
