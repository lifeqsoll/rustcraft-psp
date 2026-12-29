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
    SandstoneCarved = 36,
    SandstoneSmooth = 37,
    Cloth0 = 38,
    Cloth1 = 39,
    Cloth2 = 40,
    Cloth3 = 41,
    Cloth4 = 42,
    Cloth5 = 43,
    Cloth6 = 44,
    Cloth7 = 45,
    Cloth8 = 46,
    Cloth9 = 47,
    Cloth10 = 48,
    Cloth11 = 49,
    Cloth12 = 50,
    Cloth13 = 51,
    Cloth14 = 52,
    Cloth15 = 53,
    GoldBlock = 54,
    IronBlock = 55,
    DiamondBlock = 56,
    LapisBlock = 57,
    EmeraldBlock = 58,
    RedstoneBlock = 59,
    Obsidian = 60,
    Snow = 61,
    Glass = 62,
    Netherrack = 63,
    SoulSand = 64,
    Glowstone = 65,
    YellowFlower = 66,
    RedFlower = 67,
    OakSapling = 68,
    SpruceSapling = 69,
    BirchSapling = 70,
    JungleSapling = 71,
    MushroomInside = 72,
    MushroomBrownSkin = 73,
    MushroomStem = 74,
    MushroomRedSkin = 75,
    TreeTop = 76,
    TreeSide = 77,
    TreeSpruce = 78,
    TreeBirch = 79,
    TreeJungle = 80,
    TntTop = 81,
    TntBottom = 82,
    TntSide = 83,
    BookshelfSide = 84,
    MossyCobblestone = 85,
    WorkbenchTop = 86,
    WorkbenchFront = 87,
    WorkbenchSide = 88,
    Sponge = 89,
    Torch = 90,
    FenceIron = 91,
    ThinGlassTop = 92,
    // Reserved for the original 1.5.2 assets; these PNGs are absent from the local verified JAR.
    Fence = 93,
    NetherFence = 94,
    Ice = 95,
    WaterStill = 96,
    WaterFlow = 97,
    LavaStill = 98,
    LavaFlow = 99,
    BucketEmpty = 100,
    BucketWater = 101,
    BucketLava = 102,
}

/// One 1.5.2 liquid texture's frame timeline, advanced once per game tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiquidTextureAnimation {
    WaterStill,
    WaterFlow,
    LavaStill,
    LavaFlow,
}

impl LiquidTextureAnimation {
    pub const FRAME_WIDTH: u16 = 16;
    pub const FRAME_HEIGHT: u16 = 16;
    pub const FRAME_BYTES: usize = Self::FRAME_WIDTH as usize * Self::FRAME_HEIGHT as usize * 4;
    pub const BUNDLE_HEADER_BYTES: usize = 20;
    pub const BUNDLE_FRAME_COUNT: usize = 100;
    pub const BUNDLE_BYTES: usize =
        Self::BUNDLE_HEADER_BYTES + Self::BUNDLE_FRAME_COUNT * Self::FRAME_BYTES;

    /// Returns the source-frame index selected by the original 1.5.2 timeline.
    pub const fn frame_at_tick(self, tick: u64) -> u8 {
        match self {
            Self::WaterStill => ((tick % 64) / 2) as u8,
            Self::WaterFlow => (tick % 32) as u8,
            Self::LavaStill => {
                let phase = ((tick % 76) / 2) as u8;
                if phase <= 19 { phase } else { 38 - phase }
            }
            Self::LavaFlow => ((tick % 48) / 3) as u8,
        }
    }

    /// First unique source-frame index in the packed private liquid-frame bundle.
    pub const fn bundle_frame_offset(self) -> usize {
        match self {
            Self::WaterStill => 0,
            Self::WaterFlow => 32,
            Self::LavaStill => 64,
            Self::LavaFlow => 84,
        }
    }

    pub const fn atlas_tile(self) -> TextureTile {
        match self {
            Self::WaterStill => TextureTile::WaterStill,
            Self::WaterFlow => TextureTile::WaterFlow,
            Self::LavaStill => TextureTile::LavaStill,
            Self::LavaFlow => TextureTile::LavaFlow,
        }
    }

    pub const fn tile_frame_count(self) -> u8 {
        match self {
            Self::WaterStill | Self::WaterFlow => 32,
            Self::LavaStill => 20,
            Self::LavaFlow => 16,
        }
    }
}

/// One of the three visible faces in a small isometric hotbar block icon.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotbarBlockFace {
    Top,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockTextureFace {
    Top,
    Bottom,
    Side,
    North,
    South,
    West,
    East,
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

pub const TEXTURE_ATLAS_WIDTH: u16 = 256;
pub const TEXTURE_ATLAS_HEIGHT: u16 = 128;
pub const TEXTURE_TILE_SIZE: u16 = 16;
pub const TEXTURE_ATLAS_COLUMNS: u16 = 16;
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
    pub const fn for_inventory_item(item: crate::inventory::ItemKind) -> Option<Self> {
        match item {
            crate::inventory::ItemKind::Block(state) => Self::for_dropped_item_state(state),
            crate::inventory::ItemKind::Bucket(crate::inventory::BucketKind::Empty) => {
                Some(Self::BucketEmpty)
            }
            crate::inventory::ItemKind::Bucket(crate::inventory::BucketKind::Water) => {
                Some(Self::BucketWater)
            }
            crate::inventory::ItemKind::Bucket(crate::inventory::BucketKind::Lava) => {
                Some(Self::BucketLava)
            }
        }
    }

    pub const fn liquid_animation(self) -> Option<LiquidTextureAnimation> {
        match self {
            Self::WaterStill => Some(LiquidTextureAnimation::WaterStill),
            Self::WaterFlow => Some(LiquidTextureAnimation::WaterFlow),
            Self::LavaStill => Some(LiquidTextureAnimation::LavaStill),
            Self::LavaFlow => Some(LiquidTextureAnimation::LavaFlow),
            _ => None,
        }
    }

    pub const ALL: [Self; 103] = [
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
        Self::SandstoneCarved,
        Self::SandstoneSmooth,
        Self::Cloth0,
        Self::Cloth1,
        Self::Cloth2,
        Self::Cloth3,
        Self::Cloth4,
        Self::Cloth5,
        Self::Cloth6,
        Self::Cloth7,
        Self::Cloth8,
        Self::Cloth9,
        Self::Cloth10,
        Self::Cloth11,
        Self::Cloth12,
        Self::Cloth13,
        Self::Cloth14,
        Self::Cloth15,
        Self::GoldBlock,
        Self::IronBlock,
        Self::DiamondBlock,
        Self::LapisBlock,
        Self::EmeraldBlock,
        Self::RedstoneBlock,
        Self::Obsidian,
        Self::Snow,
        Self::Glass,
        Self::Netherrack,
        Self::SoulSand,
        Self::Glowstone,
        Self::YellowFlower,
        Self::RedFlower,
        Self::OakSapling,
        Self::SpruceSapling,
        Self::BirchSapling,
        Self::JungleSapling,
        Self::MushroomInside,
        Self::MushroomBrownSkin,
        Self::MushroomStem,
        Self::MushroomRedSkin,
        Self::TreeTop,
        Self::TreeSide,
        Self::TreeSpruce,
        Self::TreeBirch,
        Self::TreeJungle,
        Self::TntTop,
        Self::TntBottom,
        Self::TntSide,
        Self::BookshelfSide,
        Self::MossyCobblestone,
        Self::WorkbenchTop,
        Self::WorkbenchFront,
        Self::WorkbenchSide,
        Self::Sponge,
        Self::Torch,
        Self::FenceIron,
        Self::ThinGlassTop,
        Self::Fence,
        Self::NetherFence,
        Self::Ice,
        Self::WaterStill,
        Self::WaterFlow,
        Self::LavaStill,
        Self::LavaFlow,
        Self::BucketEmpty,
        Self::BucketWater,
        Self::BucketLava,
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
            20 => Some(Self::Glass),
            79 => Some(Self::Ice),
            101 => Some(Self::FenceIron),
            102 => Some(Self::ThinGlassTop),
            85 => Some(Self::Fence),
            113 => Some(Self::NetherFence),
            35 => Some(Self::Cloth0),
            _ => None,
        }
    }

    pub const fn for_dropped_item_state(state: crate::blocks::BlockState) -> Option<Self> {
        match Self::for_block_state_face(state, BlockTextureFace::Top) {
            Some(tile) => Some(tile),
            None => None,
        }
    }

    /// Original atlas tile used for one visible face of a hotbar block icon.
    pub const fn for_hotbar_block_face(legacy_id: u16, face: HotbarBlockFace) -> Option<Self> {
        Self::for_hotbar_block_state_face(crate::blocks::BlockState::from_raw(legacy_id), face)
    }

    pub const fn for_hotbar_block_state_face(
        state: crate::blocks::BlockState,
        face: HotbarBlockFace,
    ) -> Option<Self> {
        let face = match face {
            HotbarBlockFace::Top => BlockTextureFace::Top,
            HotbarBlockFace::Left | HotbarBlockFace::Right => BlockTextureFace::Side,
        };
        Self::for_block_state_face(state, face)
    }

    /// Resolve a catalog block state's original 1.5.2 tile for one face.
    pub const fn for_block_state_face(
        state: crate::blocks::BlockState,
        face: BlockTextureFace,
    ) -> Option<Self> {
        let id = state.legacy_id().raw();
        let metadata = state.metadata();
        match id {
            8 | 9 => Some(match face {
                BlockTextureFace::Top => Self::WaterStill,
                _ => Self::WaterFlow,
            }),
            10 | 11 => Some(match face {
                BlockTextureFace::Top => Self::LavaStill,
                _ => Self::LavaFlow,
            }),
            1 => Some(Self::Stone),
            2 => match face {
                BlockTextureFace::Top => Some(Self::GrassTop),
                BlockTextureFace::Bottom => Some(Self::Dirt),
                BlockTextureFace::Side
                | BlockTextureFace::North
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Some(Self::GrassSide),
            },
            3 => Some(Self::Dirt),
            4 => Some(Self::Cobblestone),
            5 => match metadata {
                1 => Some(Self::SprucePlanks),
                2 => Some(Self::BirchPlanks),
                3 => Some(Self::JunglePlanks),
                _ => Some(Self::OakPlanks),
            },
            125 if metadata <= 3 => match metadata {
                1 => Some(Self::SprucePlanks),
                2 => Some(Self::BirchPlanks),
                3 => Some(Self::JunglePlanks),
                _ => Some(Self::OakPlanks),
            },
            126 if metadata & 0x07 <= 3 => match metadata & 0x03 {
                1 => Some(Self::SprucePlanks),
                2 => Some(Self::BirchPlanks),
                3 => Some(Self::JunglePlanks),
                _ => Some(Self::OakPlanks),
            },
            6 => Some(match metadata & 3 {
                1 => Self::SpruceSapling,
                2 => Self::BirchSapling,
                3 => Self::JungleSapling,
                _ => Self::OakSapling,
            }),
            7 => Some(Self::Bedrock),
            12 => Some(Self::Sand),
            13 => Some(Self::Gravel),
            14 => Some(Self::GoldOre),
            15 => Some(Self::IronOre),
            16 => Some(Self::CoalOre),
            17 => {
                let axis = metadata & 12;
                let is_end_face = match axis {
                    0 => matches!(face, BlockTextureFace::Top | BlockTextureFace::Bottom),
                    4 => matches!(face, BlockTextureFace::West | BlockTextureFace::East),
                    8 => matches!(face, BlockTextureFace::North | BlockTextureFace::South),
                    _ => false,
                };
                Some(if is_end_face {
                    Self::TreeTop
                } else {
                    match metadata & 3 {
                        1 => Self::TreeSpruce,
                        2 => Self::TreeBirch,
                        3 => Self::TreeJungle,
                        _ => Self::TreeSide,
                    }
                })
            }
            20 => Some(Self::Glass),
            85 => Some(Self::Fence),
            113 => Some(Self::NetherFence),
            101 => Some(Self::FenceIron),
            102 => Some(match face {
                BlockTextureFace::Top | BlockTextureFace::Bottom => Self::ThinGlassTop,
                BlockTextureFace::Side
                | BlockTextureFace::North
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Self::Glass,
            }),
            21 => Some(Self::LapisOre),
            37 => Some(Self::YellowFlower),
            38 => Some(Self::RedFlower),
            39 | 40 => {
                let skin = if id == 39 {
                    Self::MushroomBrownSkin
                } else {
                    Self::MushroomRedSkin
                };
                Some(match metadata {
                    1..=9 => match face {
                        BlockTextureFace::Top => skin,
                        BlockTextureFace::North if metadata <= 3 => skin,
                        BlockTextureFace::South if metadata >= 7 => skin,
                        BlockTextureFace::West if matches!(metadata, 1 | 4 | 7) => skin,
                        BlockTextureFace::East if matches!(metadata, 3 | 6 | 9) => skin,
                        _ => Self::MushroomInside,
                    },
                    10 => match face {
                        BlockTextureFace::Side
                        | BlockTextureFace::North
                        | BlockTextureFace::South
                        | BlockTextureFace::West
                        | BlockTextureFace::East => Self::MushroomStem,
                        _ => Self::MushroomInside,
                    },
                    14 => skin,
                    15 => Self::MushroomStem,
                    _ => Self::MushroomInside,
                })
            }
            24 => match metadata {
                1 => Some(Self::SandstoneCarved),
                2 => Some(Self::SandstoneSmooth),
                _ => match face {
                    BlockTextureFace::Top => Some(Self::SandstoneTop),
                    BlockTextureFace::Bottom => Some(Self::SandstoneBottom),
                    BlockTextureFace::Side
                    | BlockTextureFace::North
                    | BlockTextureFace::South
                    | BlockTextureFace::West
                    | BlockTextureFace::East => Some(Self::SandstoneSide),
                },
            },
            35 => Some(match metadata {
                1 => Self::Cloth1,
                2 => Self::Cloth2,
                3 => Self::Cloth3,
                4 => Self::Cloth4,
                5 => Self::Cloth5,
                6 => Self::Cloth6,
                7 => Self::Cloth7,
                8 => Self::Cloth8,
                9 => Self::Cloth9,
                10 => Self::Cloth10,
                11 => Self::Cloth11,
                12 => Self::Cloth12,
                13 => Self::Cloth13,
                14 => Self::Cloth14,
                15 => Self::Cloth15,
                _ => Self::Cloth0,
            }),
            41 => Some(Self::GoldBlock),
            42 => Some(Self::IronBlock),
            43 | 44 => match metadata & 7 {
                1 => match face {
                    BlockTextureFace::Top => Some(Self::SandstoneTop),
                    BlockTextureFace::Bottom => Some(Self::SandstoneBottom),
                    BlockTextureFace::Side
                    | BlockTextureFace::North
                    | BlockTextureFace::South
                    | BlockTextureFace::West
                    | BlockTextureFace::East => Some(Self::SandstoneSide),
                },
                2 => Some(Self::OakPlanks),
                3 => Some(Self::Cobblestone),
                4 => Some(Self::Brick),
                5 => Some(Self::StoneBrick),
                6 => Some(Self::NetherBrick),
                7 => match face {
                    BlockTextureFace::Top => Some(Self::QuartzTop),
                    BlockTextureFace::Bottom => Some(Self::QuartzBottom),
                    BlockTextureFace::Side
                    | BlockTextureFace::North
                    | BlockTextureFace::South
                    | BlockTextureFace::West
                    | BlockTextureFace::East => Some(Self::QuartzSide),
                },
                _ => Some(Self::Stone),
            },
            45 => Some(Self::Brick),
            46 => Some(match face {
                BlockTextureFace::Top => Self::TntTop,
                BlockTextureFace::Bottom => Self::TntBottom,
                BlockTextureFace::Side
                | BlockTextureFace::North
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Self::TntSide,
            }),
            47 => Some(match face {
                BlockTextureFace::Top | BlockTextureFace::Bottom => Self::OakPlanks,
                BlockTextureFace::Side
                | BlockTextureFace::North
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Self::BookshelfSide,
            }),
            19 => Some(Self::Sponge),
            22 => Some(Self::LapisBlock),
            50 => Some(Self::Torch),
            48 => Some(Self::MossyCobblestone),
            49 => Some(Self::Obsidian),
            58 => Some(match face {
                BlockTextureFace::Bottom => Self::OakPlanks,
                BlockTextureFace::Top => Self::WorkbenchTop,
                BlockTextureFace::North => Self::WorkbenchFront,
                BlockTextureFace::Side
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Self::WorkbenchSide,
            }),
            56 => Some(Self::DiamondOre),
            57 => Some(Self::DiamondBlock),
            73 | 74 => Some(Self::RedstoneOre),
            78 | 80 => Some(Self::Snow),
            79 => Some(Self::Ice),
            82 => Some(Self::Clay),
            87 => Some(Self::Netherrack),
            88 => Some(Self::SoulSand),
            89 => Some(Self::Glowstone),
            98 => match metadata {
                1 => Some(Self::MossyStoneBrick),
                2 => Some(Self::CrackedStoneBrick),
                _ => Some(Self::StoneBrick),
            },
            112 => Some(Self::NetherBrick),
            133 => Some(Self::EmeraldBlock),
            152 => Some(Self::RedstoneBlock),
            155 => match face {
                BlockTextureFace::Top => Some(Self::QuartzTop),
                BlockTextureFace::Bottom => Some(Self::QuartzBottom),
                BlockTextureFace::Side
                | BlockTextureFace::North
                | BlockTextureFace::South
                | BlockTextureFace::West
                | BlockTextureFace::East => Some(Self::QuartzSide),
            },
            _ => None,
        }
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
            Self::Cobblestone => "cobblestone",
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
            Self::SandstoneCarved => "sandstone_carved",
            Self::SandstoneSmooth => "sandstone_smooth",
            Self::Cloth0 => "cloth_0",
            Self::Cloth1 => "cloth_1",
            Self::Cloth2 => "cloth_2",
            Self::Cloth3 => "cloth_3",
            Self::Cloth4 => "cloth_4",
            Self::Cloth5 => "cloth_5",
            Self::Cloth6 => "cloth_6",
            Self::Cloth7 => "cloth_7",
            Self::Cloth8 => "cloth_8",
            Self::Cloth9 => "cloth_9",
            Self::Cloth10 => "cloth_10",
            Self::Cloth11 => "cloth_11",
            Self::Cloth12 => "cloth_12",
            Self::Cloth13 => "cloth_13",
            Self::Cloth14 => "cloth_14",
            Self::Cloth15 => "cloth_15",
            Self::GoldBlock => "blockGold",
            Self::IronBlock => "blockIron",
            Self::DiamondBlock => "blockDiamond",
            Self::LapisBlock => "blockLapis",
            Self::EmeraldBlock => "blockEmerald",
            Self::RedstoneBlock => "blockRedstone",
            Self::Obsidian => "obsidian",
            Self::Snow => "snow",
            Self::Glass => "glass",
            Self::Netherrack => "hellrock",
            Self::SoulSand => "hellsand",
            Self::Glowstone => "lightgem",
            Self::YellowFlower => "yellow_flower",
            Self::RedFlower => "red_flower",
            Self::OakSapling => "oak_sapling",
            Self::SpruceSapling => "spruce_sapling",
            Self::BirchSapling => "birch_sapling",
            Self::JungleSapling => "jungle_sapling",
            Self::MushroomInside => "mushroom_inside",
            Self::MushroomBrownSkin => "mushroom_skin_brown",
            Self::MushroomStem => "mushroom_skin_stem",
            Self::MushroomRedSkin => "mushroom_skin_red",
            Self::TreeTop => "tree_top",
            Self::TreeSide => "tree_side",
            Self::TreeSpruce => "tree_spruce",
            Self::TreeBirch => "tree_birch",
            Self::TreeJungle => "tree_jungle",
            Self::TntTop => "tnt_top",
            Self::TntBottom => "tnt_bottom",
            Self::TntSide => "tnt_side",
            Self::BookshelfSide => "bookshelf",
            Self::MossyCobblestone => "mossy_cobblestone",
            Self::WorkbenchTop => "workbench_top",
            Self::WorkbenchFront => "workbench_front",
            Self::WorkbenchSide => "workbench_side",
            Self::Sponge => "sponge",
            Self::Torch => "torch",
            Self::FenceIron => "fence_iron",
            Self::ThinGlassTop => "thin_glass_top",
            Self::Fence => "fence",
            Self::NetherFence => "nether_fence",
            Self::Ice => "ice",
            Self::WaterStill => "water_still",
            Self::WaterFlow => "water_flow",
            Self::LavaStill => "lava_still",
            Self::LavaFlow => "lava_flow",
            Self::BucketEmpty => "bucket",
            Self::BucketWater => "bucket_water",
            Self::BucketLava => "bucket_lava",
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
    use super::{
        LiquidTextureAnimation, TEXTURE_ATLAS_COLUMNS, TEXTURE_ATLAS_HEIGHT, TEXTURE_ATLAS_WIDTH,
        TextureTile,
    };

    const MANIFEST: &str = include_str!("../../../assets/texture-atlas/manifest.tsv");
    const LIQUID_ANIMATION_FIXTURE: &str =
        include_str!("../tests/fixtures/mc152_liquid_animation_v1.tsv");

    #[test]
    fn liquid_texture_frame_timelines_match_the_minecraft_152_oracle_fixture() {
        let mut rows_per_texture = [0_usize; 4];
        for line in LIQUID_ANIMATION_FIXTURE.lines() {
            let mut fields = line.split('\t');
            let animation = match fields.next().expect("animation name") {
                "water_still" => LiquidTextureAnimation::WaterStill,
                "water_flow" => LiquidTextureAnimation::WaterFlow,
                "lava_still" => LiquidTextureAnimation::LavaStill,
                "lava_flow" => LiquidTextureAnimation::LavaFlow,
                name => panic!("unknown liquid animation {name}"),
            };
            let tick = fields
                .next()
                .expect("tick")
                .parse::<u64>()
                .expect("valid tick");
            let expected = fields
                .next()
                .expect("frame")
                .parse::<u8>()
                .expect("valid frame");
            assert!(
                fields.next().is_none(),
                "unexpected fixture fields in {line}"
            );
            assert_eq!(animation.frame_at_tick(tick), expected, "{line}");
            let index = match animation {
                LiquidTextureAnimation::WaterStill => 0,
                LiquidTextureAnimation::WaterFlow => 1,
                LiquidTextureAnimation::LavaStill => 2,
                LiquidTextureAnimation::LavaFlow => 3,
            };
            rows_per_texture[index] += 1;
        }
        assert_eq!(rows_per_texture, [64, 32, 76, 48]);
    }

    #[test]
    fn liquid_animation_tiles_pack_source_frames_in_stable_order() {
        for (animation, tile, first, count) in [
            (
                LiquidTextureAnimation::WaterStill,
                TextureTile::WaterStill,
                0,
                32,
            ),
            (
                LiquidTextureAnimation::WaterFlow,
                TextureTile::WaterFlow,
                32,
                32,
            ),
            (
                LiquidTextureAnimation::LavaStill,
                TextureTile::LavaStill,
                64,
                20,
            ),
            (
                LiquidTextureAnimation::LavaFlow,
                TextureTile::LavaFlow,
                84,
                16,
            ),
        ] {
            assert_eq!(tile.liquid_animation(), Some(animation));
            assert_eq!(animation.atlas_tile(), tile);
            assert_eq!(animation.bundle_frame_offset(), first);
            assert_eq!(animation.tile_frame_count(), count);
        }
        assert_eq!(LiquidTextureAnimation::BUNDLE_FRAME_COUNT, 100);
        assert_eq!(LiquidTextureAnimation::BUNDLE_BYTES, 102_420);
    }

    #[test]
    fn every_tile_stays_within_its_texel_center_bounds() {
        for (index, tile) in TextureTile::ALL.into_iter().enumerate() {
            for uv in [[-1.0, -1.0], [0.0, 0.0], [1.0, 1.0], [2.0, 2.0]] {
                let atlas = tile.atlas_uv(uv);
                assert!((0.0..=1.0).contains(&atlas[0]));
                assert!((0.0..=1.0).contains(&atlas[1]));
                let col = index % usize::from(TEXTURE_ATLAS_COLUMNS);
                let row = index / usize::from(TEXTURE_ATLAS_COLUMNS);
                let px = atlas[0] * f32::from(TEXTURE_ATLAS_WIDTH);
                let py = atlas[1] * f32::from(TEXTURE_ATLAS_HEIGHT);
                assert!((col as f32 * 16.0 + 0.5..=col as f32 * 16.0 + 15.5).contains(&px));
                assert!((row as f32 * 16.0 + 0.5..=row as f32 * 16.0 + 15.5).contains(&py));
            }
        }
    }

    #[test]
    fn known_corner_uvs_are_texel_centers() {
        assert_eq!(
            TextureTile::Stone.atlas_uv([0.0, 0.0]),
            [0.5 / 256.0, 0.5 / 128.0]
        );
        assert_eq!(
            TextureTile::MossyStoneBrick.atlas_uv([1.0, 1.0]),
            [255.5 / 256.0, 31.5 / 128.0]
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

    #[test]
    fn fluid_states_resolve_to_original_still_and_flow_tiles() {
        use super::BlockTextureFace;
        use crate::blocks::BlockState;

        for (id, still, flowing) in [
            (8_u16, TextureTile::WaterStill, TextureTile::WaterFlow),
            (9, TextureTile::WaterStill, TextureTile::WaterFlow),
            (10, TextureTile::LavaStill, TextureTile::LavaFlow),
            (11, TextureTile::LavaStill, TextureTile::LavaFlow),
        ] {
            let state = BlockState::from_raw(id);
            assert_eq!(
                TextureTile::for_block_state_face(state, BlockTextureFace::Top),
                Some(still)
            );
            assert_eq!(
                TextureTile::for_block_state_face(state, BlockTextureFace::North),
                Some(flowing)
            );
        }
    }

    #[test]
    fn bucket_item_sprites_use_the_original_152_manifest_tiles() {
        use crate::inventory::{BucketKind, ItemKind};

        assert_eq!(TextureTile::BucketEmpty as u8, 100);
        assert_eq!(TextureTile::BucketWater as u8, 101);
        assert_eq!(TextureTile::BucketLava as u8, 102);
        assert!(TextureTile::ALL.contains(&TextureTile::BucketEmpty));
        assert!(TextureTile::ALL.contains(&TextureTile::BucketWater));
        assert!(TextureTile::ALL.contains(&TextureTile::BucketLava));
        assert_eq!(
            TextureTile::for_inventory_item(ItemKind::Bucket(BucketKind::Water)),
            Some(TextureTile::BucketWater)
        );
    }

    #[test]
    fn flower_blocks_resolve_to_their_original_cutout_tiles() {
        use crate::blocks::BlockState;

        assert_eq!(
            TextureTile::for_block_state_face(
                BlockState::from_raw(37),
                super::BlockTextureFace::Top
            ),
            Some(TextureTile::YellowFlower)
        );
        assert_eq!(
            TextureTile::for_block_state_face(
                BlockState::from_raw(38),
                super::BlockTextureFace::Top
            ),
            Some(TextureTile::RedFlower)
        );
    }

    #[test]
    fn wooden_slab_states_resolve_their_plank_species_for_inventory_faces() {
        use super::BlockTextureFace;
        use crate::blocks::BlockState;

        for (wood, tile) in [
            (0_u16, TextureTile::OakPlanks),
            (1, TextureTile::SprucePlanks),
            (2, TextureTile::BirchPlanks),
            (3, TextureTile::JunglePlanks),
        ] {
            for state in [
                BlockState::from_raw(125 | (wood << 12)),
                BlockState::from_raw(126 | (wood << 12)),
                BlockState::from_raw(126 | ((wood | 8) << 12)),
            ] {
                assert_eq!(
                    TextureTile::for_block_state_face(state, BlockTextureFace::Top),
                    Some(tile)
                );
                assert_eq!(
                    TextureTile::for_block_state_face(state, BlockTextureFace::Side),
                    Some(tile)
                );
            }
        }
        for (id, metadata) in [(125_u16, 4_u16), (126, 4), (126, 12)] {
            assert_eq!(
                TextureTile::for_block_state_face(
                    BlockState::from_raw(id | (metadata << 12)),
                    BlockTextureFace::Top,
                ),
                None
            );
        }
    }

    #[test]
    fn sapling_metadata_uses_original_species_sprites_and_growth_mask() {
        use crate::blocks::BlockState;

        for (metadata, tile) in [
            (0_u16, TextureTile::OakSapling),
            (1, TextureTile::SpruceSapling),
            (2, TextureTile::BirchSapling),
            (3, TextureTile::JungleSapling),
        ] {
            let state = BlockState::from_raw(6 | (metadata << 12));
            let growing_state = BlockState::from_raw(6 | ((metadata | 8) << 12));
            assert_eq!(
                TextureTile::for_block_state_face(state, super::BlockTextureFace::Top),
                Some(tile)
            );
            assert_eq!(
                TextureTile::for_block_state_face(growing_state, super::BlockTextureFace::Top),
                Some(tile)
            );
        }
    }

    #[test]
    fn pane_states_resolve_original_side_and_top_sprites() {
        use super::BlockTextureFace;
        use crate::blocks::BlockState;

        assert_eq!(
            TextureTile::for_block_state_face(BlockState::from_raw(101), BlockTextureFace::Side)
                .map(|tile| tile as u8),
            Some(91)
        );
        assert_eq!(
            TextureTile::for_block_state_face(BlockState::from_raw(102), BlockTextureFace::Side)
                .map(|tile| tile as u8),
            Some(62)
        );
        assert_eq!(
            TextureTile::for_block_state_face(BlockState::from_raw(102), BlockTextureFace::Top)
                .map(|tile| tile as u8),
            Some(92)
        );
        assert_eq!(
            TextureTile::for_block_state_face(BlockState::from_raw(102), BlockTextureFace::Bottom)
                .map(|tile| tile as u8),
            Some(92)
        );
    }

    #[test]
    fn snow_layer_metadata_uses_the_existing_original_snow_tile() {
        use super::BlockTextureFace;
        use crate::blocks::BlockState;

        for metadata in 0_u16..8 {
            let state = BlockState::from_raw(78 | (metadata << 12));
            for face in [
                BlockTextureFace::Top,
                BlockTextureFace::Bottom,
                BlockTextureFace::Side,
                BlockTextureFace::North,
                BlockTextureFace::South,
                BlockTextureFace::West,
                BlockTextureFace::East,
            ] {
                assert_eq!(
                    TextureTile::for_block_state_face(state, face),
                    Some(TextureTile::Snow)
                );
            }
        }
    }

    #[test]
    fn ice_block_uses_the_original_ice_tile_for_every_legacy_metadata_value() {
        use super::BlockTextureFace;
        use crate::blocks::BlockState;

        for metadata in 0_u16..=15 {
            let state = BlockState::from_raw(79 | (metadata << 12));
            for face in [
                BlockTextureFace::Top,
                BlockTextureFace::Bottom,
                BlockTextureFace::Side,
                BlockTextureFace::North,
                BlockTextureFace::South,
                BlockTextureFace::West,
                BlockTextureFace::East,
            ] {
                assert_eq!(
                    TextureTile::for_block_state_face(state, face),
                    Some(TextureTile::Ice)
                );
            }
        }
        assert_eq!(TextureTile::Ice as u8, 95);
        assert_eq!(TextureTile::Ice.name(), "ice");
        assert_eq!(TextureTile::for_dropped_item(79), Some(TextureTile::Ice));
    }

    #[test]
    fn fence_families_resolve_distinct_reserved_original_tile_ids() {
        use super::{BlockTextureFace, HotbarBlockFace};
        use crate::blocks::BlockState;

        for (id, expected_tile) in [(85_u16, 93_u8), (113, 94)] {
            let state = BlockState::from_raw(id);
            assert_eq!(
                TextureTile::for_block_state_face(state, BlockTextureFace::Side)
                    .map(|tile| tile as u8),
                Some(expected_tile)
            );
            assert_eq!(
                TextureTile::for_hotbar_block_state_face(state, HotbarBlockFace::Top)
                    .map(|tile| tile as u8),
                Some(expected_tile)
            );
            assert_eq!(
                TextureTile::for_dropped_item_state(state).map(|tile| tile as u8),
                Some(expected_tile)
            );
            assert_eq!(
                TextureTile::for_dropped_item(id).map(|tile| tile as u8),
                Some(expected_tile)
            );
        }
    }
}
