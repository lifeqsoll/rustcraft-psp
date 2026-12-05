use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;
use rustcraft_save_anvil::{
    LegacyBlockLightError, LegacyChunkBlockArrays, LegacySectionBlockArrays,
    LegacySectionLightArrays, rebuild_legacy_block_light,
};

const FIXTURE: &str = include_str!("fixtures/mc152-block-light-edits-v1.tsv");
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

fn block_index(local_y: usize, local_z: usize, local_x: usize) -> usize {
    local_y * 256 + local_z * 16 + local_x
}

fn block_light_nibble(bytes: &[u8], index: usize) -> u8 {
    let packed = bytes[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
    }
}

fn set_block(blocks: &mut LegacySectionBlockArrays, x: usize, y: usize, z: usize, id: u8) {
    blocks.blocks[block_index(y, z, x)] = id;
}

fn reference_input(
    scenario: &str,
    placed: bool,
) -> (LegacyChunkBlockArrays, Vec<LegacySectionLightArrays>) {
    let mut section = LegacySectionBlockArrays {
        y: 1,
        blocks: vec![0; SECTION_BLOCK_COUNT],
        data: vec![0; NIBBLE_BYTES],
        add: None,
    };
    match scenario {
        "torch" => {}
        "glowstone" => {}
        "lava" => {}
        "redstone_ore" => {}
        "torch_water" => set_block(&mut section, 9, 4, 8, 8),
        "torch_wall" => set_block(&mut section, 9, 4, 8, 1),
        _ => panic!("unknown fixture scenario {scenario}"),
    }
    if placed {
        let source = match scenario {
            "torch" | "torch_water" | "torch_wall" => 50,
            "glowstone" => 89,
            "lava" => 10,
            "redstone_ore" => 74,
            _ => unreachable!(),
        };
        set_block(&mut section, 8, 4, 8, source);
    }
    let blocks = LegacyChunkBlockArrays {
        position: ChunkPos::new(0, 0),
        sections: vec![section],
    };
    let lighting = vec![LegacySectionLightArrays {
        y: 1,
        block_light: vec![0xa5; NIBBLE_BYTES],
        sky_light: vec![0x5a; NIBBLE_BYTES],
    }];
    (blocks, lighting)
}

#[test]
fn matches_original_1_5_2_block_light_placement_and_removal_samples() {
    for scenario in ["torch", "glowstone", "lava", "torch_water", "torch_wall"] {
        for (placed, stage) in [(true, "placed"), (false, "removed")] {
            let (blocks, mut lighting) = reference_input(scenario, placed);
            rebuild_legacy_block_light(&blocks, &mut lighting).expect("valid oracle input");

            let mut matched_samples = 0;
            for line in FIXTURE.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                let mut fields = line.split_whitespace();
                let fixture_scenario = fields.next().unwrap();
                let fixture_stage = fields.next().unwrap();
                if fixture_scenario != scenario || fixture_stage != stage {
                    continue;
                }
                let x = fields.next().unwrap().parse::<usize>().unwrap();
                let y = fields.next().unwrap().parse::<usize>().unwrap();
                let z = fields.next().unwrap().parse::<usize>().unwrap();
                let expected = fields.next().unwrap().parse::<u8>().unwrap();
                let actual =
                    block_light_nibble(&lighting[0].block_light, block_index(y % 16, z, x));
                assert_eq!(actual, expected, "{scenario}/{stage} at ({x},{y},{z})");
                matched_samples += 1;
            }
            assert_eq!(matched_samples, 245, "complete Java fixture set");
            assert!(lighting[0].sky_light.iter().all(|byte| *byte == 0x5a));
        }
    }
}

#[test]
fn matches_original_1_5_2_redstone_ore_block_light_placement_and_removal_samples() {
    for (placed, stage) in [(true, "placed"), (false, "removed")] {
        let (blocks, mut lighting) = reference_input("redstone_ore", placed);
        rebuild_legacy_block_light(&blocks, &mut lighting).expect("valid oracle input");

        let mut matched_samples = 0;
        for line in FIXTURE.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut fields = line.split_whitespace();
            let scenario = fields.next().unwrap();
            let fixture_stage = fields.next().unwrap();
            if scenario != "redstone_ore" || fixture_stage != stage {
                continue;
            }
            let x = fields.next().unwrap().parse::<usize>().unwrap();
            let y = fields.next().unwrap().parse::<usize>().unwrap();
            let z = fields.next().unwrap().parse::<usize>().unwrap();
            let expected = fields.next().unwrap().parse::<u8>().unwrap();
            let actual = block_light_nibble(&lighting[0].block_light, block_index(y % 16, z, x));
            assert_eq!(actual, expected, "redstone_ore/{stage} at ({x},{y},{z})");
            matched_samples += 1;
        }
        assert_eq!(matched_samples, 245, "complete Java fixture set");
        assert!(lighting[0].sky_light.iter().all(|byte| *byte == 0x5a));
    }
}

#[test]
fn rejects_unregistered_ids_before_changing_light_arrays() {
    let (mut blocks, mut lighting) = reference_input("torch", true);
    blocks.sections[0].blocks[block_index(4, 4, 4)] = 173;
    lighting[0].block_light[0] = 0x5a;
    let before = lighting.clone();

    assert_eq!(
        rebuild_legacy_block_light(&blocks, &mut lighting),
        Err(LegacyBlockLightError::UnregisteredBlockId {
            section_y: 1,
            block_id: 173,
        })
    );
    assert_eq!(lighting, before);
}

#[test]
fn rejects_malformed_light_arrays_without_mutating_them() {
    let (blocks, mut lighting) = reference_input("torch", true);
    lighting[0].block_light.pop();
    let before = lighting.clone();
    assert_eq!(
        rebuild_legacy_block_light(&blocks, &mut lighting),
        Err(LegacyBlockLightError::InvalidLightingArrayLength(1))
    );
    assert_eq!(lighting, before);
}
