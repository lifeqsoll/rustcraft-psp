use rustcraft_core::blocks::BlockState;
use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::dungeon::{DungeonLootStack, StoredEnchantment};
use rustcraft_core::worldgen::mineshaft_piece::{
    MineshaftCorridorSpec, MineshaftMinecartChest, MineshaftSpawnerInitialization,
    plan_mineshaft_corridor_piece_writes,
};
use rustcraft_core::worldgen::structure::MineshaftBoundingBox;

struct OracleCase {
    constructor_seed: i64,
    placement_seed: i64,
    direction: i32,
    bounds: MineshaftBoundingBox,
    has_rails: bool,
    has_spiders: bool,
    expected_rng: i64,
    expected_write_count: usize,
    expected_chests: Vec<MineshaftMinecartChest>,
    expected_spawner: Option<MineshaftSpawnerInitialization>,
    expected_writes: Vec<(BlockPos, u16)>,
}

#[test]
fn corridor_minecart_and_cave_spider_effects_match_java_152() {
    let mut case = None;
    let mut cases = 0;

    for line in include_str!("fixtures/mc152-mineshaft-corridor-entities-v1.tsv").lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                assert!(case.is_none(), "previous CASE must end before the next one");
                case = Some(OracleCase {
                    constructor_seed: fields[2].parse().unwrap(),
                    placement_seed: fields[3].parse().unwrap(),
                    direction: fields[4].parse().unwrap(),
                    bounds: MineshaftBoundingBox {
                        min_x: fields[5].parse().unwrap(),
                        min_y: fields[6].parse().unwrap(),
                        min_z: fields[7].parse().unwrap(),
                        max_x: fields[8].parse().unwrap(),
                        max_y: fields[9].parse().unwrap(),
                        max_z: fields[10].parse().unwrap(),
                    },
                    has_rails: fields[11] == "1",
                    has_spiders: fields[12] == "1",
                    expected_rng: fields[15].parse().unwrap(),
                    expected_write_count: fields[16].parse().unwrap(),
                    expected_chests: Vec::new(),
                    expected_spawner: None,
                    expected_writes: Vec::new(),
                });
                cases += 1;
            }
            "ENTITY" => {
                let current = case.as_mut().expect("CASE precedes ENTITY");
                assert_eq!(fields[1], "chest_minecart");
                let position = BlockPos::new(
                    fields[2].parse::<f64>().unwrap().floor() as i32,
                    fields[3].parse::<f64>().unwrap().floor() as i32,
                    fields[4].parse::<f64>().unwrap().floor() as i32,
                );
                let mut items = Vec::new();
                let mut index = 5;
                while index < fields.len() {
                    assert_eq!(fields[index], "SLOT");
                    items.push(DungeonLootStack {
                        slot: fields[index + 1].parse().unwrap(),
                        item_id: fields[index + 2].parse().unwrap(),
                        count: fields[index + 3].parse().unwrap(),
                        damage: fields[index + 4].parse().unwrap(),
                        stored_enchantments: Vec::new(),
                    });
                    index += 5;
                }
                current
                    .expected_chests
                    .push(MineshaftMinecartChest { position, items });
            }
            "SLOT" => {
                case.as_mut()
                    .expect("CASE precedes SLOT")
                    .expected_chests
                    .last_mut()
                    .expect("ENTITY precedes SLOT")
                    .items
                    .push(DungeonLootStack {
                        slot: fields[1].parse().unwrap(),
                        item_id: fields[2].parse().unwrap(),
                        count: fields[3].parse().unwrap(),
                        damage: fields[4].parse().unwrap(),
                        stored_enchantments: Vec::new(),
                    });
            }
            "ENCHANT" => {
                let current = case.as_mut().expect("CASE precedes ENCHANT");
                let slot = fields[1].parse::<u8>().unwrap();
                let stack = current
                    .expected_chests
                    .last_mut()
                    .expect("ENTITY precedes ENCHANT")
                    .items
                    .iter_mut()
                    .find(|stack| stack.slot == slot)
                    .expect("SLOT precedes ENCHANT");
                stack.stored_enchantments.push(StoredEnchantment {
                    id: fields[2].parse().unwrap(),
                    level: fields[3].parse().unwrap(),
                });
            }
            "SPAWNER" => {
                case.as_mut()
                    .expect("CASE precedes SPAWNER")
                    .expected_spawner = Some(MineshaftSpawnerInitialization {
                    position: BlockPos::new(
                        fields[1].parse().unwrap(),
                        fields[2].parse().unwrap(),
                        fields[3].parse().unwrap(),
                    ),
                    entity_id: fields[4],
                });
            }
            "BLOCK" => {
                case.as_mut()
                    .expect("CASE precedes BLOCK")
                    .expected_writes
                    .push((
                        BlockPos::new(
                            fields[1].parse().unwrap(),
                            fields[2].parse().unwrap(),
                            fields[3].parse().unwrap(),
                        ),
                        (fields[5].parse::<u16>().unwrap() << 12)
                            | fields[4].parse::<u16>().unwrap(),
                    ));
            }
            "END" => {
                verify_case(case.take().expect("CASE precedes END"));
            }
            other => panic!("unexpected mineshaft corridor entity row {other}"),
        }
    }

    assert!(case.is_none(), "last CASE must terminate with END");
    assert_eq!(
        cases, 14,
        "twelve flag/direction cases plus variable- and fixed-level book traces"
    );
}

fn verify_case(case: OracleCase) {
    let clip = MineshaftBoundingBox {
        min_y: case.bounds.min_y - 1,
        ..case.bounds
    };
    let mut random = JavaRandom::new(case.placement_seed);
    let actual = plan_mineshaft_corridor_piece_writes(
        MineshaftCorridorSpec {
            bounds: case.bounds,
            direction: case.direction,
            has_rails: case.has_rails,
            has_spiders: case.has_spiders,
            clip,
        },
        &mut random,
        |position| {
            Some(BlockState::from_raw(if (0..64).contains(&position.y) {
                1
            } else {
                0
            }))
        },
        |state| state.legacy_id().raw() == 1,
    )
    .unwrap_or_else(|error| {
        panic!(
            "Java corridor fixture failed for constructor seed {} placement seed {} direction {}: {error:?}",
            case.constructor_seed, case.placement_seed, case.direction
        )
    });

    let actual_writes: Vec<_> = actual
        .writes
        .iter()
        .map(|write| (write.position, write.state.raw()))
        .collect();
    assert_eq!(
        actual_writes.len(),
        case.expected_write_count,
        "block-write count for constructor seed {} placement seed {}",
        case.constructor_seed,
        case.placement_seed
    );
    assert_eq!(actual_writes, case.expected_writes);
    assert_eq!(actual.minecart_chests, case.expected_chests);
    assert_eq!(actual.cave_spawner_entity, case.expected_spawner);
    assert_eq!(random.next_long(), case.expected_rng);
}
