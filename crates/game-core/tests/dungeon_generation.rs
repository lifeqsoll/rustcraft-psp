use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::dungeon::{
    DungeonBlock, DungeonBlockAccess, DungeonFeatureError, generate_dungeon,
};

const JAVA_DUNGEONS: &str = include_str!("fixtures/mc152-dungeon-feature-v1.tsv");
const JAVA_BOOK_ENCHANTMENTS: &str =
    include_str!("fixtures/mc152-enchanted-book-enchantments-v1.tsv");

struct StoneWorld;
impl DungeonBlockAccess for StoneWorld {
    fn block_at(&self, position: BlockPos) -> Option<DungeonBlock> {
        let is_solid = (0..128).contains(&position.y);
        Some(DungeonBlock {
            block_id: u8::from(is_solid),
            is_air: !is_solid,
            is_solid,
        })
    }
}

struct DoorWorld {
    seed: i64,
    origin: BlockPos,
}
impl DungeonBlockAccess for DoorWorld {
    fn block_at(&self, position: BlockPos) -> Option<DungeonBlock> {
        let mut random = JavaRandom::new(self.seed);
        let size_x = 2 + random.next_int_bound(2).ok()?;
        let _size_z = 2 + random.next_int_bound(2).ok()?;
        let doorway = position.x == self.origin.x - size_x - 1
            && position.z == self.origin.z
            && (position.y == self.origin.y || position.y == self.origin.y + 1);
        let is_solid = (0..128).contains(&position.y) && !doorway;
        Some(DungeonBlock {
            block_id: u8::from(is_solid),
            is_air: !is_solid,
            is_solid,
        })
    }
}

struct MissingWorld;
impl DungeonBlockAccess for MissingWorld {
    fn block_at(&self, _position: BlockPos) -> Option<DungeonBlock> {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct EnchantmentRecord(u16, u8);
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct LootRecord(u8, u16, u8, u8, Vec<EnchantmentRecord>);
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct ChestRecord(i32, i32, i32, Vec<LootRecord>);
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct BlockRecord(i32, i32, i32, u8, u8);
struct DungeonCase {
    seed: i64,
    origin: BlockPos,
    door: bool,
    placed: bool,
    next_random_int: i32,
    blocks: Vec<BlockRecord>,
    chests: Vec<ChestRecord>,
    spawner_mob: Option<String>,
}

#[test]
fn dungeon_full_feature_trace_matches_java_152() {
    let cases = parse_fixture(JAVA_DUNGEONS);
    assert_eq!(cases.len(), 65);
    for case in cases {
        let mut random = JavaRandom::new(case.seed);
        let source = if case.door {
            &DoorWorld {
                seed: case.seed,
                origin: case.origin,
            } as &dyn DungeonBlockAccess
        } else {
            &StoneWorld
        };
        let generated = generate_dungeon(&mut random, case.origin, source)
            .expect("fixture world fully available");
        assert_eq!(generated.placed, case.placed, "placed seed {}", case.seed);
        let actual_blocks = normalized_blocks(generated.writes);
        if actual_blocks != case.blocks {
            let extra: Vec<_> = actual_blocks
                .iter()
                .filter(|block| !case.blocks.contains(block))
                .take(8)
                .collect();
            let missing: Vec<_> = case
                .blocks
                .iter()
                .filter(|block| !actual_blocks.contains(block))
                .take(8)
                .collect();
            panic!(
                "block writes seed {}: actual={} expected={} extra={extra:?} missing={missing:?} chest_positions={:?}",
                case.seed,
                actual_blocks.len(),
                case.blocks.len(),
                generated
                    .chests
                    .iter()
                    .map(|chest| chest.position)
                    .collect::<Vec<_>>()
            );
        }
        assert_eq!(
            random.next_int(),
            case.next_random_int,
            "RNG state seed {}",
            case.seed
        );
        assert_eq!(
            generated.spawner_mob.map(|mob| mob.as_str().to_owned()),
            case.spawner_mob,
            "spawner seed {}",
            case.seed
        );
        assert_eq!(
            normalized_chests(generated.chests),
            case.chests,
            "chest contents seed {}",
            case.seed
        );
    }
}

#[test]
fn enchanted_book_catalog_matches_the_server_registry() {
    let expected: Vec<_> = JAVA_BOOK_ENCHANTMENTS
        .lines()
        .filter(|line| line.starts_with("ENCHANT_DEF\t"))
        .map(|line| {
            let mut f = line.split('\t').skip(1);
            (
                f.next().unwrap().parse::<u16>().unwrap(),
                f.next().unwrap().parse::<u8>().unwrap(),
                f.next().unwrap().parse::<u8>().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        expected,
        rustcraft_core::worldgen::dungeon::enchanted_book_catalog()
    );
}

#[test]
fn dungeon_rejects_missing_chunk_data_instead_of_assuming_air() {
    let mut random = JavaRandom::new(12);
    assert_eq!(
        generate_dungeon(&mut random, BlockPos::new(8, 40, 8), &MissingWorld).unwrap_err(),
        DungeonFeatureError::UnavailableWorldData,
    );
}

fn parse_fixture(contents: &str) -> Vec<DungeonCase> {
    let mut cases = Vec::new();
    let mut current: Option<DungeonCase> = None;
    for line in contents
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "DUNGEON" => {
                if let Some(case) = current.take() {
                    cases.push(case);
                }
                current = Some(DungeonCase {
                    seed: fields[1].parse().unwrap(),
                    origin: BlockPos::new(
                        fields[2].parse().unwrap(),
                        fields[3].parse().unwrap(),
                        fields[4].parse().unwrap(),
                    ),
                    placed: fields[5].parse().unwrap(),
                    next_random_int: fields[6].parse().unwrap(),
                    spawner_mob: if fields[7] == "-" {
                        None
                    } else {
                        Some(fields[7].to_owned())
                    },
                    door: fields[8].parse().unwrap(),
                    blocks: Vec::new(),
                    chests: Vec::new(),
                });
            }
            "BLOCK" => current.as_mut().unwrap().blocks.push(BlockRecord(
                fields[1].parse().unwrap(),
                fields[2].parse().unwrap(),
                fields[3].parse().unwrap(),
                fields[4].parse().unwrap(),
                fields[5].parse().unwrap(),
            )),
            "CHEST" => current.as_mut().unwrap().chests.push(ChestRecord(
                fields[1].parse().unwrap(),
                fields[2].parse().unwrap(),
                fields[3].parse().unwrap(),
                Vec::new(),
            )),
            "ITEM" => current
                .as_mut()
                .unwrap()
                .chests
                .last_mut()
                .unwrap()
                .3
                .push(LootRecord(
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                    Vec::new(),
                )),
            "ENCHANT" => {
                let chest = current.as_mut().unwrap().chests.last_mut().unwrap();
                let slot: u8 = fields[1].parse().unwrap();
                let item = chest
                    .3
                    .iter_mut()
                    .find(|item| item.0 == slot)
                    .expect("ITEM precedes ENCHANT");
                item.4.push(EnchantmentRecord(
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                ));
            }
            "END" => cases.push(current.take().unwrap()),
            other => panic!("unexpected fixture row {other}"),
        }
    }
    if let Some(case) = current {
        cases.push(case);
    }
    for case in &mut cases {
        case.blocks.sort_unstable();
        case.chests.sort_unstable();
        for chest in &mut case.chests {
            chest.3.sort_unstable();
        }
    }
    cases
}

fn normalized_blocks(
    writes: Vec<rustcraft_core::worldgen::dungeon::DungeonBlockWrite>,
) -> Vec<BlockRecord> {
    let mut writes: Vec<_> = writes
        .into_iter()
        .map(|write| {
            BlockRecord(
                write.position.x,
                write.position.y,
                write.position.z,
                write.block_id,
                write.metadata,
            )
        })
        .collect();
    writes.sort_unstable();
    writes
}

fn normalized_chests(
    chests: Vec<rustcraft_core::worldgen::dungeon::DungeonChest>,
) -> Vec<ChestRecord> {
    let mut records: Vec<_> = chests
        .into_iter()
        .map(|chest| {
            let mut items: Vec<_> = chest
                .items
                .into_iter()
                .map(|item| {
                    LootRecord(
                        item.slot,
                        item.item_id,
                        item.count,
                        item.damage,
                        item.stored_enchantments
                            .into_iter()
                            .map(|enchantment| EnchantmentRecord(enchantment.id, enchantment.level))
                            .collect(),
                    )
                })
                .collect();
            items.sort_unstable();
            ChestRecord(chest.position.x, chest.position.y, chest.position.z, items)
        })
        .collect();
    records.sort_unstable();
    records
}
