//! Legacy 1.5.2 block-state encoding and profile-specific registry lookup.

/// A legacy numeric block ID stored in the low twelve bits of a block state.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LegacyBlockId(u16);

impl LegacyBlockId {
    pub const MAX: u16 = 0x0fff;

    pub const fn new(raw: u16) -> Result<Self, BlockStateError> {
        if raw > Self::MAX {
            Err(BlockStateError::LegacyIdOutOfRange)
        } else {
            Ok(Self(raw))
        }
    }

    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// Errors when constructing a compact legacy block state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockStateError {
    LegacyIdOutOfRange,
    MetadataOutOfRange,
}

/// 1.5.2/1.7.10 state encoding: legacy ID in bits 0–11, metadata in bits 12–15.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlockState(u16);

impl BlockState {
    pub const fn new(legacy_id: LegacyBlockId, metadata: u8) -> Result<Self, BlockStateError> {
        if metadata > 0x0f {
            return Err(BlockStateError::MetadataOutOfRange);
        }
        Ok(Self(((metadata as u16) << 12) | legacy_id.0))
    }

    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u16 {
        self.0
    }

    pub const fn legacy_id(self) -> LegacyBlockId {
        LegacyBlockId(self.0 & 0x0fff)
    }

    pub const fn metadata(self) -> u8 {
        (self.0 >> 12) as u8
    }
}

/// Stable internal block type identifier, separate from a version's legacy ID.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BlockTypeId(u16);

impl BlockTypeId {
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// Supported metadata bitset for one external block ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockDefinition {
    internal_id: BlockTypeId,
    legacy_id: LegacyBlockId,
    metadata_mask: u16,
}

impl BlockDefinition {
    pub const fn new(
        internal_id: BlockTypeId,
        legacy_id: LegacyBlockId,
        metadata_mask: u16,
    ) -> Self {
        Self {
            internal_id,
            legacy_id,
            metadata_mask,
        }
    }

    pub const fn internal_id(self) -> BlockTypeId {
        self.internal_id
    }

    pub const fn legacy_id(self) -> LegacyBlockId {
        self.legacy_id
    }

    pub const fn supports_metadata(self, metadata: u8) -> bool {
        metadata <= 0x0f && (self.metadata_mask & (1_u16 << metadata)) != 0
    }
}

/// Registry construction or resolution failure; unknown states never map to air.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockRegistryError {
    DuplicateInternalId,
    DuplicateLegacyId,
    MissingMetadataZero,
    UnknownLegacyId,
    UnsupportedMetadata,
}

/// Borrowed immutable mapping from version-specific states to internal types.
#[derive(Clone, Copy, Debug)]
pub struct BlockRegistry<'a> {
    definitions: &'a [BlockDefinition],
}

impl<'a> BlockRegistry<'a> {
    pub fn new(definitions: &'a [BlockDefinition]) -> Result<Self, BlockRegistryError> {
        for (index, definition) in definitions.iter().enumerate() {
            if !definition.supports_metadata(0) {
                return Err(BlockRegistryError::MissingMetadataZero);
            }
            for other in &definitions[..index] {
                if other.internal_id == definition.internal_id {
                    return Err(BlockRegistryError::DuplicateInternalId);
                }
                if other.legacy_id == definition.legacy_id {
                    return Err(BlockRegistryError::DuplicateLegacyId);
                }
            }
        }
        Ok(Self { definitions })
    }

    pub fn resolve(&self, state: BlockState) -> Result<BlockDefinition, BlockRegistryError> {
        let definition = self
            .definitions
            .iter()
            .find(|definition| definition.legacy_id == state.legacy_id())
            .copied()
            .ok_or(BlockRegistryError::UnknownLegacyId)?;
        if !definition.supports_metadata(state.metadata()) {
            return Err(BlockRegistryError::UnsupportedMetadata);
        }
        Ok(definition)
    }
}
