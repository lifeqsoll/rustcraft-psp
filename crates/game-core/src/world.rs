//! Signed world-coordinate primitives shared by simulation, storage, and render code.

/// Errors from coordinate construction or checked coordinate arithmetic.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoordinateError {
    LocalCoordinateOutOfRange,
    RegionCoordinateOutOfRange,
    ArithmeticOverflow,
    ZeroHeight,
    HeightOverflow,
}

/// A block coordinate in the unbounded signed x/z world coordinate space.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub const fn chunk(self) -> ChunkPos {
        ChunkPos::new(self.x.div_euclid(16), self.z.div_euclid(16))
    }

    pub const fn section(self) -> SectionPos {
        SectionPos::new(
            self.x.div_euclid(16),
            self.y.div_euclid(16),
            self.z.div_euclid(16),
        )
    }

    pub const fn local(self) -> LocalBlockPos {
        LocalBlockPos {
            x: self.x.rem_euclid(16) as u8,
            y: self.y.rem_euclid(16) as u8,
            z: self.z.rem_euclid(16) as u8,
        }
    }

    pub const fn local_y(self) -> u8 {
        self.y.rem_euclid(16) as u8
    }

    pub const fn offset_checked(self, x: i32, y: i32, z: i32) -> Result<Self, CoordinateError> {
        let Some(x) = self.x.checked_add(x) else {
            return Err(CoordinateError::ArithmeticOverflow);
        };
        let Some(y) = self.y.checked_add(y) else {
            return Err(CoordinateError::ArithmeticOverflow);
        };
        let Some(z) = self.z.checked_add(z) else {
            return Err(CoordinateError::ArithmeticOverflow);
        };
        Ok(Self { x, y, z })
    }
}

/// A chunk coordinate. Chunk dimensions are 16×16 in x/z.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ChunkPos {
    pub x: i32,
    pub z: i32,
}

impl ChunkPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }

    pub fn block_origin(self) -> Result<BlockPos, CoordinateError> {
        let x = self
            .x
            .checked_mul(16)
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        let z = self
            .z
            .checked_mul(16)
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        Ok(BlockPos::new(x, 0, z))
    }

    pub const fn region_and_local(self) -> (RegionPos, RegionChunkPos) {
        (
            RegionPos::new(self.x.div_euclid(32), self.z.div_euclid(32)),
            RegionChunkPos {
                x: self.x.rem_euclid(32) as u8,
                z: self.z.rem_euclid(32) as u8,
            },
        )
    }

    pub fn from_region_local(
        region: RegionPos,
        local: RegionChunkPos,
    ) -> Result<Self, CoordinateError> {
        if local.x >= 32 || local.z >= 32 {
            return Err(CoordinateError::RegionCoordinateOutOfRange);
        }
        let x = region
            .x
            .checked_mul(32)
            .and_then(|base| base.checked_add(i32::from(local.x)))
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        let z = region
            .z
            .checked_mul(32)
            .and_then(|base| base.checked_add(i32::from(local.z)))
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        Ok(Self::new(x, z))
    }
}

/// A section coordinate. x/z are chunk coordinates; y is a 16-block section.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SectionPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl SectionPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    pub fn block_origin(self) -> Result<BlockPos, CoordinateError> {
        let x = self
            .x
            .checked_mul(16)
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        let y = self
            .y
            .checked_mul(16)
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        let z = self
            .z
            .checked_mul(16)
            .ok_or(CoordinateError::ArithmeticOverflow)?;
        Ok(BlockPos::new(x, y, z))
    }
}

/// A position within a 16×16×16 section.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LocalBlockPos {
    x: u8,
    y: u8,
    z: u8,
}

impl LocalBlockPos {
    pub fn new(x: u8, y: u8, z: u8) -> Result<Self, CoordinateError> {
        if x >= 16 || y >= 16 || z >= 16 {
            return Err(CoordinateError::LocalCoordinateOutOfRange);
        }
        Ok(Self { x, y, z })
    }

    pub const fn x(self) -> u8 {
        self.x
    }

    pub const fn y(self) -> u8 {
        self.y
    }

    pub const fn z(self) -> u8 {
        self.z
    }

    /// Legacy section ordering: `(y * 16 + z) * 16 + x`.
    pub const fn section_index(self) -> usize {
        (self.y as usize * 16 + self.z as usize) * 16 + self.x as usize
    }
}

/// A coordinate within one 32×32 region file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RegionChunkPos {
    x: u8,
    z: u8,
}

impl RegionChunkPos {
    pub fn new(x: u8, z: u8) -> Result<Self, CoordinateError> {
        if x >= 32 || z >= 32 {
            return Err(CoordinateError::RegionCoordinateOutOfRange);
        }
        Ok(Self { x, z })
    }

    pub const fn x(self) -> u8 {
        self.x
    }

    pub const fn z(self) -> u8 {
        self.z
    }

    /// Vanilla region header slot: `local_x + local_z * 32`.
    pub const fn region_index(self) -> usize {
        self.x as usize + self.z as usize * 32
    }
}

/// A region-file coordinate, each covering 32×32 chunks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RegionPos {
    pub x: i32,
    pub z: i32,
}

impl RegionPos {
    pub const fn new(x: i32, z: i32) -> Self {
        Self { x, z }
    }
}

/// A profile's vertical world range `[min_y, min_y + height)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WorldLimits {
    pub min_y: i32,
    pub height: u16,
    max_y_exclusive: i32,
}

impl WorldLimits {
    pub fn new(min_y: i32, height: u16) -> Result<Self, CoordinateError> {
        if height == 0 {
            return Err(CoordinateError::ZeroHeight);
        }
        let max_y_exclusive = min_y
            .checked_add(i32::from(height))
            .ok_or(CoordinateError::HeightOverflow)?;
        Ok(Self {
            min_y,
            height,
            max_y_exclusive,
        })
    }

    pub const fn max_y_exclusive(self) -> i32 {
        self.max_y_exclusive
    }

    pub const fn contains_y(self, y: i32) -> bool {
        y >= self.min_y && y < self.max_y_exclusive
    }
}
