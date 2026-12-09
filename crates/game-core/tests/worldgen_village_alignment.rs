use rustcraft_core::java_compat::JavaRandom;
use rustcraft_core::worldgen::village::{VillageBounds, align_village_start_bounds};

const JAVA_ALIGNMENT: &str = include_str!("fixtures/mc152-village-start-alignment-v1.tsv");

struct AlignmentFixture {
    pre_bounds: [i32; 6],
    pieces: Vec<VillageBounds>,
    vertical_offset: i32,
    alignment_bound: i32,
    alignment_value: i32,
    y_shift: i32,
    aligned_bounds: [i32; 6],
}

fn fixture() -> AlignmentFixture {
    let mut pre_bounds = None;
    let mut pieces = Vec::new();
    let mut alignment = None;
    let mut aligned_bounds = None;

    for line in JAVA_ALIGNMENT
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        match fields[0] {
            "CASE" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                assert_eq!(fields[1..], ["1522013", "-42", "51", "20"]);
            }
            "PRE_BOUNDS" | "ALIGNED_BOUNDS" => {
                assert_eq!(fields.len(), 7, "fixture row: {line}");
                let bounds = std::array::from_fn(|index| fields[index + 1].parse().unwrap());
                if fields[0] == "PRE_BOUNDS" {
                    pre_bounds = Some(bounds);
                } else {
                    aligned_bounds = Some(bounds);
                }
            }
            "PIECE" => {
                assert_eq!(fields.len(), 10, "fixture row: {line}");
                pieces.push(VillageBounds {
                    min_x: fields[4].parse().unwrap(),
                    min_y: fields[5].parse().unwrap(),
                    min_z: fields[6].parse().unwrap(),
                    max_x: fields[7].parse().unwrap(),
                    max_y: fields[8].parse().unwrap(),
                    max_z: fields[9].parse().unwrap(),
                });
            }
            "ALIGN" => {
                assert_eq!(fields.len(), 5, "fixture row: {line}");
                alignment = Some((
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                    fields[4].parse().unwrap(),
                ));
            }
            _ => panic!("unknown fixture row: {line}"),
        }
    }

    let (vertical_offset, alignment_bound, alignment_value, y_shift) = alignment.unwrap();
    AlignmentFixture {
        pre_bounds: pre_bounds.unwrap(),
        pieces,
        vertical_offset,
        alignment_bound,
        alignment_value,
        y_shift,
        aligned_bounds: aligned_bounds.unwrap(),
    }
}

#[test]
fn village_start_alignment_matches_java_geometry_and_captured_shift() {
    let mut fixture = fixture();
    assert_eq!(fixture.pieces.len(), 20);

    let mut bounds = fixture.pieces[0];
    for piece in fixture.pieces.iter().skip(1) {
        bounds.min_x = bounds.min_x.min(piece.min_x);
        bounds.min_y = bounds.min_y.min(piece.min_y);
        bounds.min_z = bounds.min_z.min(piece.min_z);
        bounds.max_x = bounds.max_x.max(piece.max_x);
        bounds.max_y = bounds.max_y.max(piece.max_y);
        bounds.max_z = bounds.max_z.max(piece.max_z);
    }
    assert_eq!(
        [
            bounds.min_x,
            bounds.min_y,
            bounds.min_z,
            bounds.max_x,
            bounds.max_y,
            bounds.max_z
        ],
        fixture.pre_bounds
    );

    let original_pieces = fixture.pieces.clone();
    // Controlled Java RNG input whose nextInt(33) is 13, matching the direct
    // StructureStart alignment observation for the pinned original vector.
    let mut random = JavaRandom::new(7);

    let alignment = align_village_start_bounds(
        &mut bounds,
        fixture.pieces.iter_mut(),
        &mut random,
        fixture.vertical_offset,
    )
    .unwrap();

    assert_eq!(alignment.random_bound, Some(fixture.alignment_bound));
    assert_eq!(alignment.random_value, Some(fixture.alignment_value));
    assert_eq!(alignment.y_shift, fixture.y_shift);
    assert_eq!(
        [
            bounds.min_x,
            bounds.min_y,
            bounds.min_z,
            bounds.max_x,
            bounds.max_y,
            bounds.max_z
        ],
        fixture.aligned_bounds
    );
    for (before, after) in original_pieces.iter().zip(fixture.pieces.iter()) {
        assert_eq!(after.min_x, before.min_x);
        assert_eq!(after.min_y, before.min_y.wrapping_add(fixture.y_shift));
        assert_eq!(after.min_z, before.min_z);
        assert_eq!(after.max_x, before.max_x);
        assert_eq!(after.max_y, before.max_y.wrapping_add(fixture.y_shift));
        assert_eq!(after.max_z, before.max_z);
    }
}
