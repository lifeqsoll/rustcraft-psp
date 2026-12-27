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

#[test]
fn queue_preserves_priority_for_tile_ticks_and_can_snapshot_chunk_entries() {
    use rustcraft_core::fluids::FluidTickQueue;
    let mut q = FluidTickQueue::new().unwrap();
    let first = BlockPos::new(-17, 42, -16);
    let second = BlockPos::new(-18, 42, -16);
    let other_chunk = BlockPos::new(0, 42, 0);
    assert!(q.schedule_with_priority(first, 8, 7, 1).unwrap());
    assert!(q.schedule_with_priority(second, 10, 7, -1).unwrap());
    assert!(q.schedule_with_priority(other_chunk, 8, 7, -2).unwrap());

    assert_eq!(q.next_due(7).unwrap().position, other_chunk);
    assert_eq!(
        q.iter()
            .filter(|tick| tick.position.chunk() == first.chunk())
            .count(),
        2
    );
}

#[test]
fn queue_reschedules_a_missing_neighbor_tick_in_place() {
    use rustcraft_core::fluids::FluidTickQueue;
    let mut q = FluidTickQueue::new().unwrap();
    let position = BlockPos::new(4, 40, -8);
    assert!(q.schedule_with_priority(position, 10, 2, 1).unwrap());
    let tick = q.next_due(2).unwrap();

    assert!(q.reschedule(tick, 8).unwrap());
    assert_eq!(q.len(), 1);
    assert!(q.next_due(2).is_none());
    let deferred = q.next_due(8).unwrap();
    assert_eq!(deferred.priority, 1);
}

#[test]
fn queue_full_is_reported_without_overwriting_pending_updates() {
    use rustcraft_core::fluids::{FluidQueueError, FluidTickQueue};
    let mut q = FluidTickQueue::new().unwrap();
    for index in 0..FluidTickQueue::CAPACITY {
        assert!(
            q.schedule(
                BlockPos::new(index as i32, 40, 0),
                if index & 1 == 0 { 8 } else { 10 },
                index as u64 + 1,
            )
            .unwrap()
        );
    }
    let before = q.iter().collect::<Vec<_>>();

    assert_eq!(
        q.schedule(BlockPos::new(-1, 40, 0), 8, 1),
        Err(FluidQueueError::Full)
    );
    assert_eq!(q.iter().collect::<Vec<_>>(), before);
}

#[test]
fn queue_batch_capacity_failure_is_atomic() {
    use rustcraft_core::fluids::{FluidQueueError, FluidTickQueue, FluidTickRequest};
    let mut q = FluidTickQueue::new().unwrap();
    for index in 0..FluidTickQueue::CAPACITY - 1 {
        q.schedule(BlockPos::new(index as i32, 40, 0), 8, index as u64 + 1)
            .unwrap();
    }
    let before = q.iter().collect::<Vec<_>>();
    let batch = [
        FluidTickRequest::new(BlockPos::new(-1, 40, 0), 8, 2, 0),
        FluidTickRequest::new(BlockPos::new(-2, 40, 0), 10, 3, 1),
    ];

    assert_eq!(q.schedule_batch(&batch), Err(FluidQueueError::Full));
    assert_eq!(q.iter().collect::<Vec<_>>(), before);
}
