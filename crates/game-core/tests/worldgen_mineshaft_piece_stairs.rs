use rustcraft_core::world::BlockPos;
use rustcraft_core::worldgen::mineshaft_piece::plan_mineshaft_stairs_piece_writes;
use rustcraft_core::worldgen::structure::MineshaftBoundingBox;

#[test]
fn stair_tunnel_writes_match_java_152_for_all_four_facings() {
    let mut case_id = String::new();
    let mut direction = 0;
    let mut bounds = MineshaftBoundingBox::default();
    let mut expected = Vec::new();
    let mut expected_count = 0;
    let mut cases = 0;

    let check_case = |case_id: &str,
                      direction: i32,
                      bounds: MineshaftBoundingBox,
                      expected: &mut Vec<(BlockPos, u16)>,
                      expected_count: usize| {
        if case_id.is_empty() {
            return;
        }
        expected.sort_unstable_by_key(|entry| (entry.0.x, entry.0.y, entry.0.z));
        let actual = plan_mineshaft_stairs_piece_writes(bounds, direction, bounds)
            .expect("valid 1.5.2 stairs piece");
        assert_eq!(actual.len(), expected_count, "write count in {case_id}");
        let actual: Vec<_> = actual
            .into_iter()
            .map(|write| (write.position, write.state.raw()))
            .collect();
        assert_eq!(actual, *expected, "Java 1.5.2 stair writes in {case_id}");
        expected.clear();
    };

    for line in include_str!("fixtures/mc152-mineshaft-stairs-v1.tsv").lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "CASE" => {
                case_id = format!("dir-{}-seed-{}", fields[4], fields[2]);
                direction = fields[4].parse().unwrap();
                bounds = MineshaftBoundingBox {
                    min_x: fields[5].parse().unwrap(),
                    min_y: fields[6].parse().unwrap(),
                    min_z: fields[7].parse().unwrap(),
                    max_x: fields[8].parse().unwrap(),
                    max_y: fields[9].parse().unwrap(),
                    max_z: fields[10].parse().unwrap(),
                };
                expected_count = fields[13].parse().unwrap();
                cases += 1;
            }
            "BLOCK" => {
                let position = BlockPos::new(
                    fields[1].parse().unwrap(),
                    fields[2].parse().unwrap(),
                    fields[3].parse().unwrap(),
                );
                let legacy_id: u16 = fields[4].parse().unwrap();
                let metadata: u16 = fields[5].parse().unwrap();
                expected.push((position, (metadata << 12) | legacy_id));
            }
            "END" => check_case(&case_id, direction, bounds, &mut expected, expected_count),
            other => panic!("unexpected mineshaft fixture row {other}"),
        }
    }
    assert_eq!(cases, 4, "one Java fixture for each piece facing");
}
