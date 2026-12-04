//! Stable 1.5.2 saved-world tile assignments for the private local RGBA atlas.

/// Tile number in the 8-by-8 atlas built from `assets/texture-atlas/manifest.tsv`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextureTile {
    Stone = 0,
    GrassTop = 1,
    GrassSide = 2,
    Dirt = 3,
    Bedrock = 4,
    Sand = 5,
    Gravel = 6,
    GoldOre = 7,
    IronOre = 8,
    CoalOre = 9,
    LapisOre = 10,
    SandstoneTop = 11,
    SandstoneBottom = 12,
    SandstoneSide = 13,
    DiamondOre = 14,
    RedstoneOre = 15,
    Clay = 16,
    Cobblestone = 17,
    StoneBrick = 18,
    Brick = 19,
    NetherBrick = 20,
    OakPlanks = 21,
    SprucePlanks = 22,
    BirchPlanks = 23,
    JunglePlanks = 24,
    QuartzTop = 25,
    QuartzBottom = 26,
    QuartzSide = 27,
    StoneSlabTop = 28,
    StoneSlabSide = 29,
    CrackedStoneBrick = 30,
    MossyStoneBrick = 31,
    DeadBush = 32,
    TallGrass = 33,
    Fern = 34,
    Reeds = 35,
}

/// One of the three visible faces in a small isometric hotbar block icon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotbarBlockFace {
    Top,
    Left,
    Right,
}

impl HotbarBlockFace {
    /// 8-bit RGB shade used by the 1.5.2 fixed-function block renderer.
    pub const fn legacy_152_shade(self) -> u8 {
        match self {
            Self::Top => 255,
            Self::Left => 153,
            Self::Right => 204,
        }
    }
}

pub const TEXTURE_ATLAS_WIDTH: u16 = 128;
pub const TEXTURE_ATLAS_HEIGHT: u16 = 128;
pub const TEXTURE_TILE_SIZE: u16 = 16;
pub const TEXTURE_ATLAS_COLUMNS: u16 = 8;
pub const TEXTURE_ATLAS_BYTES: usize =
    TEXTURE_ATLAS_WIDTH as usize * TEXTURE_ATLAS_HEIGHT as usize * 4;

/// Source rectangle `(x, y, width, height)` for the vanilla 1.5.2 hotbar.
pub const HOTBAR_BACKGROUND_RECT: [u16; 4] = [0, 0, 182, 22];
/// Source rectangle `(x, y, width, height)` for the selected hotbar slot.
pub const HOTBAR_SELECTED_RECT: [u16; 4] = [0, 22, 24, 22];
/// Pixel spacing between adjacent slot origins in the vanilla hotbar.
pub const HOTBAR_SLOT_SPACING: u16 = 20;

/// Projects one unit-cube vertex with the 1.5.2 GUI block-item rotation.
///
/// Feather Gen2 maps the original `bhi.a(Lawv;Lbge;Lwm;II)V` GUI item path to
/// `ItemRenderer.renderGuiItem` and `bgf.a(Lapa;IF)V` to
/// `BlockRenderer.renderAsItem`. Their `-90°/+90°` Y rotations cancel for a
/// full cube; the remaining transform flips Z, rotates X by 210°, then Y by
/// 45°, and scales by ten GUI pixels per block. Returned Y is screen-down.
pub fn project_legacy_152_item_block_vertex(vertex: [f32; 3]) -> [f32; 2] {
    const COS_45: f32 = core::f32::consts::FRAC_1_SQRT_2;
    const SIN_45: f32 = core::f32::consts::FRAC_1_SQRT_2;
    const COS_210: f32 = -0.866_025_4;
    const SIN_210: f32 = -0.5;

    let x = vertex[0] - 0.5;
    let y = vertex[1] - 0.5;
    let z = 0.5 - vertex[2];
    let x_after_yaw = COS_45 * x + SIN_45 * z;
    let z_after_yaw = -SIN_45 * x + COS_45 * z;
    let y_after_pitch = COS_210 * y - SIN_210 * z_after_yaw;
    [10.0 * x_after_yaw, 10.0 * y_after_pitch]
}

impl TextureTile {
    pub const ALL: [Self; 36] = [
        Self::Stone,
        Self::GrassTop,
        Self::GrassSide,
        Self::Dirt,
        Self::Bedrock,
        Self::Sand,
        Self::Gravel,
        Self::GoldOre,
        Self::IronOre,
        Self::CoalOre,
        Self::LapisOre,
        Self::SandstoneTop,
        Self::SandstoneBottom,
        Self::SandstoneSide,
        Self::DiamondOre,
        Self::RedstoneOre,
        Self::Clay,
        Self::Cobblestone,
        Self::StoneBrick,
        Self::Brick,
        Self::NetherBrick,
        Self::OakPlanks,
        Self::SprucePlanks,
        Self::BirchPlanks,
        Self::JunglePlanks,
        Self::QuartzTop,
        Self::QuartzBottom,
        Self::QuartzSide,
        Self::StoneSlabTop,
        Self::StoneSlabSide,
        Self::CrackedStoneBrick,
        Self::MossyStoneBrick,
        Self::DeadBush,
        Self::TallGrass,
        Self::Fern,
        Self::Reeds,
    ];

    /// Atlas tile used for the simple crossed sprite shown for a dropped block item.
    pub const fn for_dropped_item(legacy_id: u16) -> Option<Self> {
        match legacy_id {
            1 => Some(Self::Stone),
            2 => Some(Self::GrassSide),
            3 => Some(Self::Dirt),
            4 => Some(Self::Cobblestone),
            5 => Some(Self::OakPlanks),
            7 => Some(Self::Bedrock),
            12 => Some(Self::Sand),
            13 => Some(Self::Gravel),
            14 => Some(Self::GoldOre),
            15 => Some(Self::IronOre),
            16 => Some(Self::CoalOre),
            _ => None,
        }
    }

    /// Original atlas tile used for one visible face of a hotbar block icon.
    pub const fn for_hotbar_block_face(legacy_id: u16, face: HotbarBlockFace) -> Option<Self> {
        if legacy_id == 2 {
            return match face {
                HotbarBlockFace::Top => Some(Self::GrassTop),
                HotbarBlockFace::Left | HotbarBlockFace::Right => Some(Self::GrassSide),
            };
        }
        Self::for_dropped_item(legacy_id)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Stone => "stone",
            Self::GrassTop => "grass_top_tinted",
            Self::GrassSide => "grass_side_composite",
            Self::Dirt => "dirt",
            Self::Bedrock => "bedrock",
            Self::Sand => "sand",
            Self::Gravel => "gravel",
            Self::GoldOre => "oreGold",
            Self::IronOre => "oreIron",
            Self::CoalOre => "oreCoal",
            Self::LapisOre => "oreLapis",
            Self::SandstoneTop => "sandstone_top",
            Self::SandstoneBottom => "sandstone_bottom",
            Self::SandstoneSide => "sandstone_side",
            Self::DiamondOre => "oreDiamond",
            Self::RedstoneOre => "oreRedstone",
            Self::Clay => "clay",
            Self::Cobblestone => "stoneMoss",
            Self::StoneBrick => "stonebricksmooth",
            Self::Brick => "brick",
            Self::NetherBrick => "netherBrick",
            Self::OakPlanks => "wood",
            Self::SprucePlanks => "wood_spruce",
            Self::BirchPlanks => "wood_birch",
            Self::JunglePlanks => "wood_jungle",
            Self::QuartzTop => "quartzblock_top",
            Self::QuartzBottom => "quartzblock_bottom",
            Self::QuartzSide => "quartzblock_side",
            Self::StoneSlabTop => "stoneslab_top",
            Self::StoneSlabSide => "stoneslab_side",
            Self::CrackedStoneBrick => "stonebricksmooth_cracked",
            Self::MossyStoneBrick => "stonebricksmooth_mossy",
            Self::DeadBush => "deadbush",
            Self::TallGrass => "tallgrass",
            Self::Fern => "fern",
            Self::Reeds => "reeds",
        }
    }

    /// Maps block-local UVs to the centers of texels in this atlas tile.
    /// Clamping prevents interpolation from sampling a neighboring block tile.
    pub fn atlas_uv(self, uv: [f32; 2]) -> [f32; 2] {
        let index = self as u16;
        let x = (index % TEXTURE_ATLAS_COLUMNS) * TEXTURE_TILE_SIZE;
        let y = (index / TEXTURE_ATLAS_COLUMNS) * TEXTURE_TILE_SIZE;
        let scale = f32::from(TEXTURE_TILE_SIZE - 1);
        [
            (f32::from(x) + 0.5 + uv[0].clamp(0.0, 1.0) * scale) / f32::from(TEXTURE_ATLAS_WIDTH),
            (f32::from(y) + 0.5 + uv[1].clamp(0.0, 1.0) * scale) / f32::from(TEXTURE_ATLAS_HEIGHT),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::TextureTile;

    const MANIFEST: &str = include_str!("../../../assets/texture-atlas/manifest.tsv");

    #[test]
    fn every_tile_stays_within_its_texel_center_bounds() {
        for (index, tile) in TextureTile::ALL.into_iter().enumerate() {
            for uv in [[-1.0, -1.0], [0.0, 0.0], [1.0, 1.0], [2.0, 2.0]] {
                let atlas = tile.atlas_uv(uv);
                assert!((0.0..=1.0).contains(&atlas[0]));
                assert!((0.0..=1.0).contains(&atlas[1]));
                let col = index % 8;
                let row = index / 8;
                let px = atlas[0] * 128.0;
                let py = atlas[1] * 128.0;
                assert!((col as f32 * 16.0 + 0.5..=col as f32 * 16.0 + 15.5).contains(&px));
                assert!((row as f32 * 16.0 + 0.5..=row as f32 * 16.0 + 15.5).contains(&py));
            }
        }
    }

    #[test]
    fn known_corner_uvs_are_texel_centers() {
        assert_eq!(
            TextureTile::Stone.atlas_uv([0.0, 0.0]),
            [0.5 / 128.0, 0.5 / 128.0]
        );
        assert_eq!(
            TextureTile::MossyStoneBrick.atlas_uv([1.0, 1.0]),
            [127.5 / 128.0, 63.5 / 128.0]
        );
    }

    #[test]
    fn tile_numbers_and_names_match_the_private_packer_manifest() {
        let mut rows = MANIFEST
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'));
        for (index, tile) in TextureTile::ALL.into_iter().enumerate() {
            let row = rows.next().expect("manifest contains every atlas tile");
            let mut fields = row.split('\t');
            assert_eq!(
                fields.next().and_then(|field| field.parse::<usize>().ok()),
                Some(index)
            );
            assert_eq!(fields.next(), Some(tile.name()));
        }
        assert!(rows.next().is_none());
    }
}
