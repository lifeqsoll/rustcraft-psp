use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::carver::LegacyCaveCarver;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;

#[test]
fn cave_carving_matches_152_reference_for_signed_seed_cases() {
    let carver = LegacyCaveCarver::new().unwrap();
    let fixture = include_str!("fixtures/mc152-carver-stage-v1.tsv");
    let mut cases = 0;

    for line in fixture.lines().filter(|line| line.starts_with("CASE\t")) {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 9);
        let seed = fields[1].parse::<i64>().unwrap();
        let world_type = match fields[2] {
            "default" => LegacyWorldType::Default,
            other => panic!("unexpected world type {other}"),
        };
        let chunk_x = fields[3].parse::<i32>().unwrap();
        let chunk_z = fields[4].parse::<i32>().unwrap();
        let expected_surface = u32::from_str_radix(fields[5], 16).unwrap();
        let expected_caves = u32::from_str_radix(fields[6], 16).unwrap();

        let mut generator = LegacyOverworldGenerator::new(seed, world_type).unwrap();
        let mut blocks = generator
            .surface_block_ids_for_chunk(chunk_x, chunk_z)
            .unwrap();
        assert_eq!(
            crc32(&blocks),
            expected_surface,
            "surface {seed} {chunk_x},{chunk_z}"
        );
        let biome_ids = generator.biome_ids_for_chunk(chunk_x, chunk_z).unwrap();
        let stats = carver
            .carve_chunk(seed, chunk_x, chunk_z, &mut blocks, &biome_ids)
            .unwrap();
        assert_eq!(
            stats.changed_blocks > 0,
            expected_surface != expected_caves,
            "cave change presence {seed} {chunk_x},{chunk_z}"
        );
        assert_eq!(
            crc32(&blocks),
            expected_caves,
            "caves {seed} {chunk_x},{chunk_z}"
        );
        cases += 1;
    }

    assert_eq!(cases, 6);
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
