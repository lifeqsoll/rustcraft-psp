use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;
use rustcraft_save_anvil::{
    LegacyChunkBlockArrays, LegacySectionBlockArrays, LegacySectionLightArrays,
    LegacySkylightChunk, LegacySkylightRebuild, legacy_152_block_light_properties,
    rebuild_legacy_skylight_chunks,
};

const FIXTURE: &str = include_str!("fixtures/mc152-cross-chunk-skylight-r1.tsv");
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

fn make_chunk(chunk_x: i32, has_opening: bool, placed: bool) -> LegacyChunkBlockArrays {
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
    if chunk_x == 0 && has_opening && !placed {
        upper.blocks[block_index(8, 8, 15)] = 0;
    }
    LegacyChunkBlockArrays {
        position: ChunkPos::new(chunk_x, 0),
        sections: vec![lower, upper],
    }
}

fn blank_lighting() -> Vec<LegacySectionLightArrays> {
    (0..=1)
        .map(|y| LegacySectionLightArrays {
            y,
            block_light: vec![0x5a; NIBBLE_BYTES],
            sky_light: vec![0; NIBBLE_BYTES],
        })
        .collect()
}

fn assert_fixture_stage(
    stage: &str,
    blocks: &[LegacyChunkBlockArrays; 2],
    left_light: &mut [LegacySectionLightArrays],
    right_light: &mut [LegacySectionLightArrays],
    opacity: &[u8; 4096],
) {
    let mut loaded = [
        LegacySkylightChunk::new(&blocks[0], left_light),
        LegacySkylightChunk::new(&blocks[1], right_light),
    ];
    rebuild_legacy_skylight_chunks(&mut loaded, opacity).expect("valid adjacent loaded chunks");

    let mut matched = 0;
    for line in FIXTURE.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let x = fields.next().unwrap().parse::<usize>().unwrap();
        let y = fields.next().unwrap().parse::<usize>().unwrap();
        let z = fields.next().unwrap().parse::<usize>().unwrap();
        if fields.next() != Some(stage) {
            continue;
        }
        let expected = fields.next().unwrap().parse::<u8>().unwrap();
        let chunk_index = usize::from(x >= 16);
        let local_x = x & 15;
        let actual = nibble(
            &loaded[chunk_index].lighting[y / 16].sky_light,
            block_index(y % 16, z, local_x),
        );
        assert_eq!(actual, expected, "{stage} at world ({x}, {y}, {z})");
        matched += 1;
    }
    assert_eq!(matched, 200, "complete Java fixture set for {stage}");
}

#[test]
fn matches_original_1_5_2_light_transfer_across_chunk_boundary() {
    let opacity = opacity_table();
    for stage in ["before", "placed", "removed"] {
        let opening = stage != "placed";
        let blocks = [
            make_chunk(0, opening, !opening),
            make_chunk(1, false, false),
        ];
        let mut left_light = blank_lighting();
        let mut right_light = blank_lighting();
        let original_block_light = [
            left_light
                .iter()
                .map(|section| section.block_light.clone())
                .collect::<Vec<_>>(),
            right_light
                .iter()
                .map(|section| section.block_light.clone())
                .collect::<Vec<_>>(),
        ];
        let mut loaded = [
            LegacySkylightChunk::new(&blocks[0], &mut left_light),
            LegacySkylightChunk::new(&blocks[1], &mut right_light),
        ];
        rebuild_legacy_skylight_chunks(&mut loaded, &opacity)
            .expect("valid adjacent loaded chunks");

        let mut matched = 0;
        for line in FIXTURE.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut fields = line.split_whitespace();
            let x = fields.next().unwrap().parse::<usize>().unwrap();
            let y = fields.next().unwrap().parse::<usize>().unwrap();
            let z = fields.next().unwrap().parse::<usize>().unwrap();
            if fields.next() != Some(stage) {
                continue;
            }
            let expected = fields.next().unwrap().parse::<u8>().unwrap();
            let chunk_index = usize::from(x >= 16);
            let local_x = x & 15;
            let actual = nibble(
                &loaded[chunk_index].lighting[y / 16].sky_light,
                block_index(y % 16, z, local_x),
            );
            assert_eq!(actual, expected, "{stage} at world ({x}, {y}, {z})");
            matched += 1;
        }
        assert_eq!(matched, 200, "complete Java fixture set");
        assert_eq!(
            [
                loaded[0]
                    .lighting
                    .iter()
                    .map(|section| section.block_light.clone())
                    .collect::<Vec<_>>(),
                loaded[1]
                    .lighting
                    .iter()
                    .map(|section| section.block_light.clone())
                    .collect::<Vec<_>>(),
            ],
            original_block_light,
            "SkyLight rebuild must preserve BlockLight"
        );
    }
}

#[test]
fn sequential_opacity_edits_remove_stale_skylight_using_existing_java_fixtures() {
    let opacity = opacity_table();
    let mut blocks = [make_chunk(0, true, false), make_chunk(1, false, false)];
    let mut left_light = blank_lighting();
    let mut right_light = blank_lighting();
    let original_block_light = [
        left_light
            .iter()
            .map(|section| section.block_light.clone())
            .collect::<Vec<_>>(),
        right_light
            .iter()
            .map(|section| section.block_light.clone())
            .collect::<Vec<_>>(),
    ];

    assert_fixture_stage(
        "before",
        &blocks,
        &mut left_light,
        &mut right_light,
        &opacity,
    );

    let roof_index = block_index(8, 8, 15);
    blocks[0].sections[1].blocks[roof_index] = 1;
    assert_fixture_stage(
        "placed",
        &blocks,
        &mut left_light,
        &mut right_light,
        &opacity,
    );

    blocks[0].sections[1].blocks[roof_index] = 0;
    assert_fixture_stage(
        "removed",
        &blocks,
        &mut left_light,
        &mut right_light,
        &opacity,
    );

    assert_eq!(
        [
            left_light
                .iter()
                .map(|section| section.block_light.clone())
                .collect::<Vec<_>>(),
            right_light
                .iter()
                .map(|section| section.block_light.clone())
                .collect::<Vec<_>>(),
        ],
        original_block_light,
        "SkyLight edits must preserve BlockLight exactly"
    );
}

#[test]
fn cooperative_skylight_rebuild_respects_operation_budget_and_java_fixture() {
    let opacity = opacity_table();
    let blocks = [make_chunk(0, true, false), make_chunk(1, false, false)];
    let mut left_light = blank_lighting();
    let mut right_light = blank_lighting();
    let mut loaded = [
        LegacySkylightChunk::new(&blocks[0], &mut left_light),
        LegacySkylightChunk::new(&blocks[1], &mut right_light),
    ];
    let mut rebuild = LegacySkylightRebuild::new(&loaded[..], &opacity).unwrap();
    let mut total_operations = 0;
    loop {
        let progress = rebuild.step(&mut loaded[..], 4_096).unwrap();
        assert!(progress.processed_operations <= 4_096);
        total_operations += progress.processed_operations;
        if progress.complete {
            break;
        }
        assert!(progress.processed_operations > 0);
    }
    assert!(total_operations > 4_096);

    let mut matched = 0;
    for line in FIXTURE.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let x = fields.next().unwrap().parse::<usize>().unwrap();
        let y = fields.next().unwrap().parse::<usize>().unwrap();
        let z = fields.next().unwrap().parse::<usize>().unwrap();
        if fields.next() != Some("before") {
            continue;
        }
        let expected = fields.next().unwrap().parse::<u8>().unwrap();
        let chunk_index = usize::from(x >= 16);
        let actual = nibble(
            &loaded[chunk_index].lighting[y / 16].sky_light,
            block_index(y % 16, z, x & 15),
        );
        assert_eq!(actual, expected, "before at world ({x}, {y}, {z})");
        matched += 1;
    }
    assert_eq!(matched, 200, "complete Java fixture set");
}

#[test]
fn malformed_later_chunk_does_not_mutate_earlier_chunk_lighting() {
    let opacity = opacity_table();
    let blocks = [make_chunk(0, true, false), make_chunk(1, false, false)];
    let mut left_light = blank_lighting();
    let mut right_light = blank_lighting();
    right_light[1].sky_light.pop();
    let before = [left_light.clone(), right_light.clone()];
    let mut loaded = [
        LegacySkylightChunk::new(&blocks[0], &mut left_light),
        LegacySkylightChunk::new(&blocks[1], &mut right_light),
    ];
    assert!(rebuild_legacy_skylight_chunks(&mut loaded, &opacity).is_err());
    assert_eq!(loaded[0].lighting, before[0]);
    assert_eq!(loaded[1].lighting, before[1]);
}
