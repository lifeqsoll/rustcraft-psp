use rustcraft_core::{
    java_compat::JavaRandom,
    worldgen::structure::{MineshaftPieceKind, MineshaftStartPredicate, MineshaftStartTopology},
};

const FLAGS: &str = include_str!("fixtures/mc152-mineshaft-corridor-flags-v1.tsv");

#[test]
fn corridor_constructor_flags_match_verified_java_start_vectors() {
    let predicate = MineshaftStartPredicate::default();
    let mut topology = None;
    let mut checked = 0;

    for line in FLAGS
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<_> = line.split('\t').collect();
        match fields[0] {
            "START" => {
                assert_eq!(fields.len(), 4);
                let source_seed = fields[1].parse().unwrap();
                let source_x = fields[2].parse().unwrap();
                let source_z = fields[3].parse().unwrap();
                let mut random = JavaRandom::new(source_seed);
                let _feature_skip = random.next_int();
                assert!(predicate.is_feature_chunk(&mut random, source_x, source_z));
                topology = Some(MineshaftStartTopology::generate(
                    source_x,
                    source_z,
                    &mut random,
                ));
            }
            "CORRIDOR" => {
                assert_eq!(fields.len(), 4);
                let index: usize = fields[1].parse().unwrap();
                let expected_rails = fields[2] == "1";
                let expected_spiders = fields[3] == "1";
                let piece = &topology.as_ref().expect("START precedes flags").pieces[index];
                assert_eq!(piece.kind, MineshaftPieceKind::Corridor, "piece {index}");
                assert_eq!(piece.has_rails, expected_rails, "rails in piece {index}");
                assert_eq!(
                    piece.has_spiders, expected_spiders,
                    "spider corridor in piece {index}"
                );
                checked += 1;
            }
            other => panic!("unexpected corridor flag fixture row: {other}"),
        }
    }

    assert_eq!(checked, 200, "two complete verified Java starts");
}
