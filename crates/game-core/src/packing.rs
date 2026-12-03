//! Bounded compact storage primitives; this is not a vanilla disk codec.

use alloc::vec::Vec;

/// Packed-bit storage construction and access errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackedBitsError {
    InvalidBitWidth,
    LengthOverflow,
    AllocationFailed,
    IndexOutOfBounds,
    ValueOutOfRange,
}

/// LSB-first contiguous packed values with widths from one through sixteen bits.
#[derive(Debug, Eq, PartialEq)]
pub struct PackedBits {
    bytes: Vec<u8>,
    len: usize,
    bits_per_entry: u8,
}

impl PackedBits {
    pub fn new(bits_per_entry: u8, len: usize) -> Result<Self, PackedBitsError> {
        if !(1..=16).contains(&bits_per_entry) {
            return Err(PackedBitsError::InvalidBitWidth);
        }
        let total_bits = len
            .checked_mul(usize::from(bits_per_entry))
            .ok_or(PackedBitsError::LengthOverflow)?;
        let byte_len = total_bits / 8 + usize::from(total_bits % 8 != 0);
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(byte_len)
            .map_err(|_| PackedBitsError::AllocationFailed)?;
        bytes.resize(byte_len, 0);
        Ok(Self {
            bytes,
            len,
            bits_per_entry,
        })
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn bits_per_entry(&self) -> u8 {
        self.bits_per_entry
    }

    pub const fn packed_bytes(&self) -> usize {
        self.bytes.len()
    }

    /// Retained byte-vector capacity used by this packed array.
    pub const fn memory_bytes(&self) -> usize {
        self.bytes.capacity()
    }

    pub fn get(&self, index: usize) -> Result<u16, PackedBitsError> {
        let bit_offset = self.bit_offset(index)?;
        let mut value = 0_u16;
        for bit in 0..self.bits_per_entry {
            let absolute_bit = bit_offset + usize::from(bit);
            let byte = self.bytes[absolute_bit / 8];
            let set = (byte >> (absolute_bit % 8)) & 1;
            value |= u16::from(set) << bit;
        }
        Ok(value)
    }

    pub fn set(&mut self, index: usize, value: u16) -> Result<(), PackedBitsError> {
        let bit_offset = self.bit_offset(index)?;
        let value_mask = (1_u32 << self.bits_per_entry) - 1;
        if u32::from(value) > value_mask {
            return Err(PackedBitsError::ValueOutOfRange);
        }
        for bit in 0..self.bits_per_entry {
            let absolute_bit = bit_offset + usize::from(bit);
            let byte = &mut self.bytes[absolute_bit / 8];
            let mask = 1_u8 << (absolute_bit % 8);
            if ((value >> bit) & 1) != 0 {
                *byte |= mask;
            } else {
                *byte &= !mask;
            }
        }
        Ok(())
    }

    fn bit_offset(&self, index: usize) -> Result<usize, PackedBitsError> {
        if index >= self.len {
            return Err(PackedBitsError::IndexOutOfBounds);
        }
        index
            .checked_mul(usize::from(self.bits_per_entry))
            .ok_or(PackedBitsError::LengthOverflow)
    }
}

/// Palette allocation, encoding, or lookup errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PaletteError {
    Empty,
    TooManyStates,
    AllocationFailed,
    IndexOutOfBounds,
    PackedBits(PackedBitsError),
}

impl From<PackedBitsError> for PaletteError {
    fn from(error: PackedBitsError) -> Self {
        match error {
            PackedBitsError::AllocationFailed => Self::AllocationFailed,
            other => Self::PackedBits(other),
        }
    }
}

/// Immutable local palette and packed entry indices for one state array.
#[derive(Debug, Eq, PartialEq)]
pub struct PackedPalette {
    palette: Vec<crate::blocks::BlockState>,
    indices: PackedBits,
}

impl PackedPalette {
    pub fn from_states(states: &[crate::blocks::BlockState]) -> Result<Self, PaletteError> {
        if states.is_empty() {
            return Err(PaletteError::Empty);
        }

        let mut palette = Vec::new();
        palette
            .try_reserve_exact(states.len())
            .map_err(|_| PaletteError::AllocationFailed)?;
        palette.extend_from_slice(states);
        palette.sort_unstable();
        palette.dedup();
        if palette.len() > usize::from(u16::MAX) + 1 {
            return Err(PaletteError::TooManyStates);
        }
        if palette.len() < states.len() {
            let mut compact_palette = Vec::new();
            compact_palette
                .try_reserve_exact(palette.len())
                .map_err(|_| PaletteError::AllocationFailed)?;
            compact_palette.extend_from_slice(&palette);
            palette = compact_palette;
        }

        let palette_max_index = palette.len() - 1;
        let bits_per_entry = if palette_max_index == 0 {
            1
        } else {
            (usize::BITS - palette_max_index.leading_zeros()) as u8
        };
        let mut indices = PackedBits::new(bits_per_entry, states.len())?;
        for (index, state) in states.iter().copied().enumerate() {
            let palette_index = palette
                .binary_search(&state)
                .map_err(|_| PaletteError::TooManyStates)?;
            indices.set(index, palette_index as u16)?;
        }
        Ok(Self { palette, indices })
    }

    pub const fn len(&self) -> usize {
        self.indices.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub const fn palette_len(&self) -> usize {
        self.palette.len()
    }

    pub const fn bits_per_entry(&self) -> u8 {
        self.indices.bits_per_entry()
    }

    pub const fn packed_bytes(&self) -> usize {
        self.indices.packed_bytes()
    }

    /// Retained palette and packed-index capacity, excluding struct metadata.
    pub const fn memory_bytes(&self) -> usize {
        self.palette.capacity() * core::mem::size_of::<crate::blocks::BlockState>()
            + self.indices.memory_bytes()
    }

    pub fn get(&self, index: usize) -> Result<crate::blocks::BlockState, PaletteError> {
        let palette_index = self
            .indices
            .get(index)
            .map_err(|_| PaletteError::IndexOutOfBounds)?;
        self.palette
            .get(usize::from(palette_index))
            .copied()
            .ok_or(PaletteError::IndexOutOfBounds)
    }
}

/// Nibble-array view over caller-owned bytes, low nibble first.
pub struct NibbleArray<'a> {
    bytes: &'a mut [u8],
    len: usize,
}

/// Nibble-array size or indexed access errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NibbleError {
    BufferTooShort,
    IndexOutOfBounds,
    ValueOutOfRange,
}

impl<'a> NibbleArray<'a> {
    pub fn new(bytes: &'a mut [u8], len: usize) -> Result<Self, NibbleError> {
        let required_bytes = len / 2 + len % 2;
        if bytes.len() < required_bytes {
            return Err(NibbleError::BufferTooShort);
        }
        Ok(Self { bytes, len })
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, index: usize) -> Result<u8, NibbleError> {
        if index >= self.len {
            return Err(NibbleError::IndexOutOfBounds);
        }
        let byte = self.bytes[index / 2];
        Ok(if index & 1 == 0 {
            byte & 0x0f
        } else {
            byte >> 4
        })
    }

    pub fn set(&mut self, index: usize, value: u8) -> Result<(), NibbleError> {
        if index >= self.len {
            return Err(NibbleError::IndexOutOfBounds);
        }
        if value > 0x0f {
            return Err(NibbleError::ValueOutOfRange);
        }
        let byte = &mut self.bytes[index / 2];
        if index & 1 == 0 {
            *byte = (*byte & 0xf0) | value;
        } else {
            *byte = (*byte & 0x0f) | (value << 4);
        }
        Ok(())
    }
}
