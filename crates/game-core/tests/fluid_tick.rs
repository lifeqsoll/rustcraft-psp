use rustcraft_core::{
    blocks::BlockState,
    fluids::{blocks_flow, flow_tick},
    java_compat::JavaRandom,
    world::BlockPos,
};

fn state(id: i32, m: i32) -> BlockState {
    BlockState::from_raw((id as u16) | ((m as u16) << 12))
}

#[test]
fn original_server_flow_callbacks_match_state_and_rng() {
    let mut ticks = 0;
    let mut materials = 0;
    for line in include_str!("fixtures/mc152-flow-tick-v1.txt").lines() {
        if let Some(row) = line.strip_prefix("M ") {
            let parts: Vec<u16> = row.split_whitespace().map(|v| v.parse().unwrap()).collect();
            assert_eq!(
                blocks_flow(BlockState::from_raw(parts[0])),
                parts[1] == 1,
                "{line}"
            );
            materials += 1;
            continue;
        }
        let row: Vec<i32> = line
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        let (id, m, layout) = (row[0], row[1], row[2]);
        let read = |p: BlockPos| {
            Some(match (p.x, p.y - 64, p.z, layout) {
                (0, 0, 0, _) => state(id, m),
                (0, -1, 0, 6) => state(9, 0),
                (2, -1, 0, 5) => state(0, 0),
                (_, -1, _, 1..) => state(1, 0),
                (-1, 0, 0, 2 | 3) | (1, 0, 0, 3) => state(id + 1, 0),
                (0, 1, 0, 4) => state(id + 1, 2),
                (1, 0, 0, 7) => state(1, 0),
                (1, 0, 0, 8) => state(id + 1, 4),
                (0, 1, 0, 9) => state(id, 11),
                _ => state(0, 0),
            })
        };
        let mut rng = JavaRandom::new(3);
        let out = flow_tick(BlockPos::new(0, 64, 0), false, &mut rng, read).unwrap();
        for (index, (x, y, z)) in [
            (0, 0, 0),
            (0, -1, 0),
            (-1, 0, 0),
            (1, 0, 0),
            (0, 0, -1),
            (0, 0, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let pos = BlockPos::new(x, 64 + y, z);
            let actual = out
                .writes()
                .iter()
                .find(|w| w.position == pos)
                .map_or_else(|| read(pos).unwrap(), |w| w.state);
            assert_eq!(
                i32::from(actual.legacy_id().raw()) * 16 + i32::from(actual.metadata()),
                row[index + 3],
                "{line} at {pos:?}"
            );
        }
        assert_eq!(rng.next_int(), row[9], "{line}");
        ticks += 1;
    }
    assert_eq!(ticks, 320);
    assert_eq!(materials, 159);
}

#[test]
fn all_lava_levels_and_contact_directions_match_server() {
    let mut count = 0;
    for row in include_str!("fixtures/mc152-lava-contact-v1.txt").lines() {
        let v: Vec<i32> = row
            .split_whitespace()
            .skip(1)
            .map(|s| s.parse().unwrap())
            .collect();
        let (x, y, z) = [
            (-1, 0, 0),
            (1, 0, 0),
            (0, -1, 0),
            (0, 1, 0),
            (0, 0, -1),
            (0, 0, 1),
        ][v[2] as usize];
        let pos = BlockPos::new(0, 64, 0);
        let lava = state(v[0], v[1]);
        let neighbor = BlockPos::new(x, 64 + y, z);
        let result = rustcraft_core::fluids::lava_contact(pos, lava, |p| {
            Some(if p == neighbor {
                state(9, 0)
            } else {
                state(0, 0)
            })
        })
        .unwrap();
        assert_eq!(result.legacy_id().raw(), v[3] as u16, "{row}");
        count += 1;
    }
    assert_eq!(count, 192);
}

#[test]
fn material_predicate_matches_every_registered_legacy_block() {
    let mut rows = 0;
    for line in include_str!("fixtures/mc152-flow-tick-v1.txt").lines() {
        let Some(row) = line.strip_prefix("M ") else {
            continue;
        };
        let v: Vec<u16> = row.split_whitespace().map(|x| x.parse().unwrap()).collect();
        assert_eq!(blocks_flow(BlockState::from_raw(v[0])), v[1] == 1, "{line}");
        rows += 1;
    }
    assert_eq!(rows, 159);
}

#[test]
fn queue_keeps_earliest_duplicate_and_stable_due_order() {
    use rustcraft_core::fluids::FluidTickQueue;
    let mut q = FluidTickQueue::new().unwrap();
    let a = BlockPos::new(1, 2, 3);
    let b = BlockPos::new(2, 2, 3);
    assert!(q.schedule(a, 8, 9).unwrap());
    assert!(q.schedule(b, 10, 5).unwrap());
    assert!(!q.schedule(a, 8, 12).unwrap());
    assert!(q.schedule(a, 8, 7).unwrap());
    assert_eq!(q.len(), 2);
    let first = q.next_due(6).unwrap();
    assert_eq!(first.position, b);
    assert!(q.remove(first));
    let next = q.next_due(7).unwrap();
    assert_eq!(next.position, a);
}
