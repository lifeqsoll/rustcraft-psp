use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;
use rustcraft_save_anvil::{
    LegacyChunkBlockArrays, LegacyHeightMapError, LegacySectionBlockArrays,
    LegacySectionLightArrays, legacy_152_block_light_properties, rebuild_legacy_column_skylight,
    rebuild_legacy_height_map,
};

const ORACLE_FIXTURE: &str = include_str!("fixtures/mc152-heightmap-edits-v2.tsv");
const SKY_LIGHT_FIXTURE: &str = include_str!("fixtures/mc152-direct-skylight-r1.tsv");
const COLUMN_COUNT: usize = 256;
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

fn block_index(local_y: usize, local_z: usize, local_x: usize) -> usize {
    local_y * 256 + local_z * 16 + local_x
}

fn blank_section_lighting(y: u8) -> LegacySectionLightArrays {
    LegacySectionLightArrays {
        y,
        block_light: vec![0x5a; NIBBLE_BYTES],
        sky_light: vec![0; NIBBLE_BYTES],
    }
}

fn nibble(bytes: &[u8], index: usize) -> u8 {
    let packed = bytes[index / 2];
    if index & 1 == 0 {
        packed & 0x0f
    } else {
        packed >> 4
    }
}

fn vanilla_152_opacity_table() -> [u8; 4096] {
    core::array::from_fn(|id| {
        legacy_152_block_light_properties(id as u16)
            .map_or(0, |properties| properties.light_opacity)
    })
}

fn reference_chunk(scenario: &str, after: bool) -> LegacyChunkBlockArrays {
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
        }
    }
    lower.blocks[block_index(10, 3, 2)] = 1;

    match (scenario, after) {
        ("remove_opaque", false) | ("place_opaque", true) => {
            upper.blocks[block_index(4, 3, 2)] = 1;
        }
        ("place_transparent", true) => {
            upper.blocks[block_index(4, 3, 2)] = 20;
        }
        ("place_water", true) => {
            upper.blocks[block_index(4, 3, 2)] = 8;
        }
        _ => {}
    }

    LegacyChunkBlockArrays {
        position: ChunkPos::new(-2, 3),
        sections: vec![lower, upper],
    }
}

fn oracle_height_map(scenario: &str, stage: &str) -> [i32; COLUMN_COUNT] {
    let row = ORACLE_FIXTURE
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let matches = fields.next() == Some(scenario) && fields.next() == Some(stage);
            let column = fields.next()?.parse::<usize>().ok()?;
            let height = fields.next()?.parse::<i32>().ok()?;
            matches.then_some((column, height))
        })
        .expect("oracle fixture row exists");
    let mut expected = [1; COLUMN_COUNT];
    expected[row.0] = row.1;
    expected
}

#[test]
fn rebuilds_1_5_2_height_map_for_opaque_and_transparent_block_edits() {
    let opacity = vanilla_152_opacity_table();

    for scenario in [
        "place_opaque",
        "remove_opaque",
        "place_transparent",
        "place_water",
    ] {
        for (after, stage) in [(false, "before"), (true, "after")] {
            let actual = rebuild_legacy_height_map(&reference_chunk(scenario, after), &opacity)
                .expect("valid 1.5.2 chunk arrays");
            assert_eq!(
                actual,
                oracle_height_map(scenario, stage),
                "{scenario} {stage}"
            );
        }
    }
}

#[test]
fn uses_the_add_array_high_nibble_when_selecting_block_opacity() {
    let mut section = LegacySectionBlockArrays {
        y: 2,
        blocks: vec![0; SECTION_BLOCK_COUNT],
        data: vec![0; NIBBLE_BYTES],
        add: Some(vec![0; NIBBLE_BYTES]),
    };
    let index = block_index(5, 2, 1);
    section.blocks[index] = 2;
    section.add.as_mut().unwrap()[index / 2] = 1 << 4;

    let chunk = LegacyChunkBlockArrays {
        position: ChunkPos::new(0, 0),
        sections: vec![section],
    };
    let mut opacity = [0; 4096];
    opacity[0x102] = 15;

    let height_map = rebuild_legacy_height_map(&chunk, &opacity).unwrap();
    assert_eq!(height_map[2 * 16 + 1], 2 * 16 + 5 + 1);
    assert_eq!(height_map[0], 0);
}

#[test]
fn rebuilds_column_skylight_from_original_1_5_2_samples() {
    let opacity = vanilla_152_opacity_table();

    for scenario in [
        "place_opaque",
        "remove_opaque",
        "place_transparent",
        "place_water",
    ] {
        for (after, stage) in [(false, "before"), (true, "after")] {
            let blocks = reference_chunk(scenario, after);
            let mut lighting = vec![blank_section_lighting(0), blank_section_lighting(1)];
            let mut matched_samples = 0;
            let block_light_before: Vec<Vec<u8>> = lighting
                .iter()
                .map(|section| section.block_light.clone())
                .collect();

            rebuild_legacy_column_skylight(&blocks, &mut lighting, &opacity)
                .expect("valid block and light arrays");

            for line in SKY_LIGHT_FIXTURE.lines() {
                if line.starts_with('#') || line.trim().is_empty() {
                    continue;
                }
                let mut fields = line.split_whitespace();
                let fixture_scenario = fields.next().unwrap();
                let fixture_stage = fields.next().unwrap();
                if fixture_scenario != scenario || fixture_stage != stage {
                    continue;
                }
                matched_samples += 1;
                let local_x = fields.next().unwrap().parse::<usize>().unwrap();
                let local_z = fields.next().unwrap().parse::<usize>().unwrap();
                let y = fields.next().unwrap().parse::<usize>().unwrap();
                let expected_sky = fields.next().unwrap().parse::<u8>().unwrap();
                let expected_block = fields.next().unwrap().parse::<u8>().unwrap();
                let index = block_index(y % 16, local_z, local_x);
                assert_eq!(
                    nibble(&lighting[y / 16].sky_light, index),
                    expected_sky,
                    "{scenario} {stage} at ({local_x}, {y}, {local_z})"
                );
                assert_eq!(expected_block, 0, "oracle fixture contains no block light");
            }
            assert_eq!(matched_samples, 96, "complete oracle sample set");
            assert_eq!(
                lighting
                    .iter()
                    .map(|section| section.block_light.clone())
                    .collect::<Vec<_>>(),
                block_light_before,
                "direct skylight rebuild must preserve block light"
            );
        }
    }
}

#[test]
fn rejects_light_arrays_without_mutating_them() {
    let blocks = reference_chunk("place_opaque", false);
    let mut lighting = vec![blank_section_lighting(0), blank_section_lighting(1)];
    lighting[1].sky_light.pop();
    let before = lighting.clone();

    assert_eq!(
        rebuild_legacy_column_skylight(&blocks, &mut lighting, &[0; 4096]),
        Err(rustcraft_save_anvil::LegacyColumnSkylightError::InvalidLightingArrayLength(1))
    );
    assert_eq!(lighting, before);
}

#[test]
fn rejects_duplicate_and_out_of_range_sections() {
    let mut duplicate = reference_chunk("place_opaque", false);
    duplicate.sections.push(duplicate.sections[0].clone());
    let opacity = [0; 4096];
    assert_eq!(
        rebuild_legacy_height_map(&duplicate, &opacity),
        Err(LegacyHeightMapError::DuplicateSection(0))
    );

    let mut out_of_range = reference_chunk("place_opaque", false);
    out_of_range.sections[0].y = 16;
    assert_eq!(
        rebuild_legacy_height_map(&out_of_range, &opacity),
        Err(LegacyHeightMapError::InvalidSectionY(16))
    );
}

#[test]
fn rejects_malformed_legacy_block_arrays() {
    let mut chunk = reference_chunk("place_opaque", false);
    chunk.sections[0].data.pop();
    assert_eq!(
        rebuild_legacy_height_map(&chunk, &[0; 4096]),
        Err(LegacyHeightMapError::InvalidBlockArrayLength(0))
    );
}
