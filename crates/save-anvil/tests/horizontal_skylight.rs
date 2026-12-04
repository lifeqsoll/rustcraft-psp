use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;
use rustcraft_save_anvil::{
    LegacyChunkBlockArrays, LegacySectionBlockArrays, LegacySectionLightArrays,
    legacy_152_block_light_properties, rebuild_legacy_skylight,
};

const FIXTURE: &str = include_str!("fixtures/mc152-horizontal-skylight-r1.tsv");
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

fn block_index(local_y: usize, local_z: usize, local_x: usize) -> usize {
    local_y * 256 + local_z * 16 + local_x
}

fn nibble(bytes: &[u8], index: usize) -> u8 {
    let packed = bytes[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
    }
}

fn opacity_table() -> [u8; 4096] {
    core::array::from_fn(|id| {
        legacy_152_block_light_properties(id as u16)
            .map_or(0, |properties| properties.light_opacity)
    })
}

fn reference_input(
    scenario: &str,
    stage: &str,
) -> (LegacyChunkBlockArrays, Vec<LegacySectionLightArrays>) {
    let mut lower = LegacySectionBlockArrays {
        y: 0,
        blocks: vec![0; SECTION_BLOCK_COUNT],
        data: vec![0; NIBBLE_BYTES],
        add: None,
    };
    let mut upper = LegacySectionBlockArrays {
        y: 1,
        blocks: vec![0; SECTION_BLOCK_COUNT],
        data: vec![0; NIBBLE_BYTES],
        add: None,
    };

    for local_z in 0..16 {
        for local_x in 0..16 {
            lower.blocks[block_index(0, local_z, local_x)] = 1;
            upper.blocks[block_index(8, local_z, local_x)] = 1;
        }
    }
    let roof_block = match (scenario, stage) {
        (_, "before" | "removed") => 0,
        ("opaque", "placed") => 1,
        ("glass", "placed") => 20,
        ("water", "placed") => 8,
        _ => panic!("unknown oracle case {scenario}/{stage}"),
    };
    upper.blocks[block_index(8, 8, 8)] = roof_block;

    let blocks = LegacyChunkBlockArrays {
        position: ChunkPos::new(0, 0),
        sections: vec![lower, upper],
    };
    let lighting = (0..=1)
        .map(|y| LegacySectionLightArrays {
            y,
            block_light: vec![0x5a; NIBBLE_BYTES],
            sky_light: vec![0; NIBBLE_BYTES],
        })
        .collect();
    (blocks, lighting)
}

#[test]
fn matches_original_1_5_2_horizontal_skylight_edits() {
    let opacity = opacity_table();
    for scenario in ["opaque", "glass", "water"] {
        for stage in ["before", "placed", "removed"] {
            let (blocks, mut lighting) = reference_input(scenario, stage);
            let block_light_before: Vec<Vec<u8>> = lighting
                .iter()
                .map(|section| section.block_light.clone())
                .collect();
            rebuild_legacy_skylight(&blocks, &mut lighting, &opacity)
                .expect("valid 1.5.2 block and light arrays");

            let mut matched_samples = 0;
            for line in FIXTURE.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                let mut fields = line.split_whitespace();
                if fields.next() != Some(scenario) || fields.next() != Some(stage) {
                    continue;
                }
                let x = fields.next().unwrap().parse::<usize>().unwrap();
                let y = fields.next().unwrap().parse::<usize>().unwrap();
                let z = fields.next().unwrap().parse::<usize>().unwrap();
                let expected = fields.next().unwrap().parse::<u8>().unwrap();
                let index = block_index(y % 16, z, x);
                let actual = nibble(&lighting[y / 16].sky_light, index);
                assert_eq!(actual, expected, "{scenario}/{stage} at ({x}, {y}, {z})");
                matched_samples += 1;
            }
            assert_eq!(matched_samples, 833, "complete Java fixture set");
            assert_eq!(
                lighting
                    .iter()
                    .map(|section| section.block_light.clone())
                    .collect::<Vec<_>>(),
                block_light_before,
                "SkyLight rebuild must preserve BlockLight"
            );
        }
    }
}

#[test]
fn malformed_horizontal_skylight_input_does_not_mutate_light_arrays() {
    let opacity = opacity_table();
    let (blocks, mut lighting) = reference_input("glass", "before");
    lighting[1].sky_light.pop();
    let before = lighting.clone();
    assert!(rebuild_legacy_skylight(&blocks, &mut lighting, &opacity).is_err());
    assert_eq!(lighting, before);
}
