use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::worldgen::noise::{ImprovedNoise, OctaveNoise};

const POINTS: [[f64; 3]; 4] = [
    [0.0, 0.0, 0.0],
    [0.125, 0.5, -0.75],
    [-12.5, 17.25, -31.125],
    [4097.125, -8193.5, 257.75],
];

#[test]
fn improved_noise_samples_match_152_reference_bits() {
    let fixture = include_str!("fixtures/mc152-noise-samples-v1.tsv");
    let mut count = 0;
    for row in fixture
        .lines()
        .filter(|line| line.starts_with("IMPROVED\t"))
    {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 4);
        let seed = fields[1].parse::<i64>().unwrap();
        let point_index = fields[2].parse::<usize>().unwrap();
        let expected = u64::from_str_radix(fields[3], 16).unwrap();
        let mut random = JavaRandom::new(seed);
        let noise = ImprovedNoise::new(&mut random);
        let point = POINTS[point_index];
        let actual = noise.sample(point[0], point[1], point[2]).to_bits();
        assert_eq!(actual, expected, "seed {seed}, point {point_index}");
        count += 1;
    }
    assert_eq!(count, 24);
}

#[test]
fn octave_noise_regions_match_152_reference_bits() {
    let fixture = include_str!("fixtures/mc152-noise-samples-v1.tsv");
    let mut count = 0;
    for row in fixture.lines().filter(|line| line.starts_with("PERLIN\t")) {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 15);
        let seed = fields[1].parse::<i64>().unwrap();
        assert_eq!(fields[2].parse::<usize>().unwrap(), 12);
        let mut random = JavaRandom::new(seed);
        let noise = OctaveNoise::new(&mut random, 4).unwrap();
        let actual = noise
            .generate_region_3d(-3, -2, 7, 2, 3, 2, 0.125, 0.25, 0.125)
            .unwrap();
        let expected: Vec<u64> = fields[3..]
            .iter()
            .map(|bits| u64::from_str_radix(bits, 16).unwrap())
            .collect();
        assert_eq!(actual.len(), expected.len());
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(actual.to_bits(), expected, "seed {seed}, sample {index}");
        }
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn improved_noise_region_matches_152_reference_bits() {
    let fixture = include_str!("fixtures/mc152-noise-samples-v1.tsv");
    let mut count = 0;
    for row in fixture.lines().filter(|line| line.starts_with("GRID\t")) {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 15);
        let seed = fields[1].parse::<i64>().unwrap();
        assert_eq!(fields[2].parse::<usize>().unwrap(), 12);
        let mut random = JavaRandom::new(seed);
        let expected: Vec<u64> = fields[3..]
            .iter()
            .map(|bits| u64::from_str_radix(bits, 16).unwrap())
            .collect();
        let noise = OctaveNoise::new(&mut random, 1).unwrap();
        let actual = noise
            .generate_region_3d(-3, -2, 7, 2, 3, 2, 0.125, 0.25, 0.125)
            .unwrap();
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(actual.to_bits(), expected, "seed {seed}, sample {index}");
        }
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn octave_noise_2d_regions_match_152_reference_bits() {
    let fixture = include_str!("fixtures/mc152-noise-samples-v1.tsv");
    let mut count = 0;
    for row in fixture.lines().filter(|line| line.starts_with("PERLIN2\t")) {
        let fields: Vec<_> = row.split('\t').collect();
        assert_eq!(fields.len(), 7);
        let seed = fields[1].parse::<i64>().unwrap();
        assert_eq!(fields[2].parse::<usize>().unwrap(), 4);
        let mut random = JavaRandom::new(seed);
        let noise = OctaveNoise::new(&mut random, 4).unwrap();
        let actual = noise.generate_region_2d(-3, 7, 2, 2, 0.125, 0.125).unwrap();
        let expected: Vec<u64> = fields[3..]
            .iter()
            .map(|bits| u64::from_str_radix(bits, 16).unwrap())
            .collect();
        for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(actual.to_bits(), expected, "seed {seed}, sample {index}");
        }
        count += 1;
    }
    assert_eq!(count, 6);
}

#[test]
fn octave_noise_x_slices_are_bit_identical_to_full_regions() {
    for (origin_x, origin_y, origin_z, size_x, size_y, size_z, scales) in [
        (
            -37,
            -2,
            91,
            5,
            17,
            5,
            [684.412 / 80.0, 684.412 / 160.0, 684.412 / 80.0],
        ),
        (-16, 0, -28, 5, 17, 5, [684.412, 684.412, 684.412]),
        (4097, 10, -8193, 16, 1, 16, [0.0625, 1.0, 0.0625]),
    ] {
        let mut random = JavaRandom::new(-987_654_321);
        let noise = OctaveNoise::new(&mut random, 16).unwrap();
        let full = noise
            .generate_region_3d(
                origin_x, origin_y, origin_z, size_x, size_y, size_z, scales[0], scales[1],
                scales[2],
            )
            .unwrap();
        let mut sliced = vec![0.0; full.len()];
        for x in 0..size_x {
            let slice_len = size_y * size_z;
            noise
                .generate_region_3d_x_slice_into(
                    origin_x,
                    origin_y,
                    origin_z,
                    size_x,
                    x,
                    size_y,
                    size_z,
                    scales[0],
                    scales[1],
                    scales[2],
                    &mut sliced[x * slice_len..(x + 1) * slice_len],
                )
                .unwrap();
        }
        assert_eq!(
            sliced
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            full.iter().map(|value| value.to_bits()).collect::<Vec<_>>()
        );

        let mut columns = vec![0.0; full.len()];
        for x in 0..size_x {
            for z in 0..size_z {
                let column_start = (x * size_z + z) * size_y;
                noise
                    .generate_region_3d_xz_column_into(
                        origin_x,
                        origin_y,
                        origin_z,
                        size_x,
                        x,
                        size_y,
                        size_z,
                        z,
                        scales[0],
                        scales[1],
                        scales[2],
                        &mut columns[column_start..column_start + size_y],
                    )
                    .unwrap();
            }
        }
        assert_eq!(
            columns
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            full.iter().map(|value| value.to_bits()).collect::<Vec<_>>()
        );
    }
}
