use rustcraft_core::chunks::SECTION_BLOCK_COUNT;
use rustcraft_core::world::ChunkPos;
use rustcraft_save_anvil::{
    LegacyBlockLightChunk, LegacyChunkBlockArrays, LegacySectionBlockArrays,
    LegacySectionLightArrays, rebuild_legacy_block_light_chunks,
};

const FIXTURE: &str = include_str!("fixtures/mc152-block-light-chunk-edge-v1.tsv");
const NIBBLE_BYTES: usize = SECTION_BLOCK_COUNT / 2;

fn block_index(local_y: usize, local_z: usize, local_x: usize) -> usize {
    local_y * 256 + local_z * 16 + local_x
}

fn get_nibble(bytes: &[u8], index: usize) -> u8 {
    let byte = bytes[index / 2];
    if index & 1 == 0 {
        byte & 0x0f
    } else {
        byte >> 4
    }
}

fn chunk_blocks(position: ChunkPos, torch: bool) -> LegacyChunkBlockArrays {
    let mut blocks = vec![0; SECTION_BLOCK_COUNT];
    if torch {
        blocks[block_index(4, 8, 15)] = 50;
    }
    LegacyChunkBlockArrays {
        position,
        sections: vec![LegacySectionBlockArrays {
            y: 1,
            blocks,
            data: vec![0; NIBBLE_BYTES],
            add: None,
        }],
    }
}

fn lighting() -> Vec<LegacySectionLightArrays> {
    vec![LegacySectionLightArrays {
        y: 1,
        block_light: vec![0xa5; NIBBLE_BYTES],
        sky_light: vec![0x5a; NIBBLE_BYTES],
    }]
}

fn rebuild_and_match(placed: bool) {
    let west = chunk_blocks(ChunkPos::new(0, 0), placed);
    let east = chunk_blocks(ChunkPos::new(1, 0), false);
    let mut west_light = lighting();
    let mut east_light = lighting();
    let mut chunks = [
        LegacyBlockLightChunk::new(&west, &mut west_light),
        LegacyBlockLightChunk::new(&east, &mut east_light),
    ];
    rebuild_legacy_block_light_chunks(&mut chunks).expect("valid adjacent-chunk oracle input");

    let stage = if placed { "placed" } else { "removed" };
    let mut matched = 0;
    for line in FIXTURE
        .lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
    {
        let mut fields = line.split_whitespace();
        let fixture_stage = fields.next().unwrap();
        if fixture_stage != stage {
            continue;
        }
        let world_x = fields.next().unwrap().parse::<usize>().unwrap();
        let world_y = fields.next().unwrap().parse::<usize>().unwrap();
        let world_z = fields.next().unwrap().parse::<usize>().unwrap();
        let expected = fields.next().unwrap().parse::<u8>().unwrap();
        let chunk_index = world_x / 16;
        let local_x = world_x % 16;
        let local_y = world_y % 16;
        let index = block_index(local_y, world_z, local_x);
        let arrays = if chunk_index == 0 {
            &west_light
        } else {
            &east_light
        };
        let actual = get_nibble(&arrays[0].block_light, index);
        assert_eq!(
            actual, expected,
            "{stage} at ({world_x},{world_y},{world_z})"
        );
        matched += 1;
    }
    assert_eq!(matched, 420, "complete Java edge fixture stage");
    assert!(west_light[0].sky_light.iter().all(|byte| *byte == 0x5a));
    assert!(east_light[0].sky_light.iter().all(|byte| *byte == 0x5a));
}

#[test]
fn matches_original_152_block_light_across_loaded_chunk_edge_on_placement_and_removal() {
    rebuild_and_match(true);
    rebuild_and_match(false);
}

#[test]
fn validates_every_chunk_before_mutating_any_light_array() {
    let west = chunk_blocks(ChunkPos::new(0, 0), true);
    let mut bad_east = chunk_blocks(ChunkPos::new(1, 0), false);
    bad_east.sections[0].blocks[block_index(4, 8, 8)] = 255;
    let mut bad_add = vec![0; NIBBLE_BYTES];
    bad_add[block_index(4, 8, 8) / 2] |= 0xf0;
    bad_east.sections[0].add = Some(bad_add);
    let mut west_light = lighting();
    let mut east_light = lighting();
    let west_before = west_light.clone();
    let east_before = east_light.clone();
    let mut chunks = [
        LegacyBlockLightChunk::new(&west, &mut west_light),
        LegacyBlockLightChunk::new(&bad_east, &mut east_light),
    ];

    assert!(rebuild_legacy_block_light_chunks(&mut chunks).is_err());
    assert_eq!(west_light, west_before);
    assert_eq!(east_light, east_before);
}
