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

#[test]
fn fluid_block_batch_rejects_queue_saturation_before_world_mutation() {
    use rustcraft_core::{
        chunks::{BlockQuery, ChunkBlockWrite, ChunkStore, ChunkStoreConfig},
        fluids::{FluidCommitError, FluidTickQueue, FluidTickRequest, commit_fluid_block_batch},
        world::ChunkPos,
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let changed = BlockPos::new(2, 40, 3);
    let mut queue = FluidTickQueue::new().unwrap();
    for index in 0..FluidTickQueue::CAPACITY {
        queue
            .schedule(
                BlockPos::new(index as i32, 60, 0),
                if index & 1 == 0 { 8 } else { 10 },
                index as u64 + 1,
            )
            .unwrap();
    }
    let queued_before = queue.iter().collect::<Vec<_>>();

    assert_eq!(
        commit_fluid_block_batch(
            &mut chunks,
            &mut queue,
            &[ChunkBlockWrite::new(changed, state(3, 0))],
            &[FluidTickRequest::new(changed, 8, 5, 0)],
        ),
        Err(FluidCommitError::Queue(
            rustcraft_core::fluids::FluidQueueError::Full
        ))
    );
    assert_eq!(
        chunks.resident_block(handle, changed),
        Ok(BlockQuery::Loaded(state(0, 0)))
    );
    assert_eq!(queue.iter().collect::<Vec<_>>(), queued_before);
}

#[test]
fn fluid_block_batch_keeps_queue_unchanged_when_storage_rejects_writes() {
    use rustcraft_core::{
        chunks::{ChunkBlockWrite, ChunkStore, ChunkStoreConfig},
        fluids::{FluidCommitError, FluidTickQueue, FluidTickRequest, commit_fluid_block_batch},
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let mut queue = FluidTickQueue::new().unwrap();
    let writes = [ChunkBlockWrite::new(BlockPos::new(2, 40, 3), state(3, 0))];
    let requests = [FluidTickRequest::new(BlockPos::new(2, 40, 3), 8, 5, 0)];

    assert_eq!(
        commit_fluid_block_batch(&mut chunks, &mut queue, &writes, &requests),
        Err(FluidCommitError::Chunk(
            rustcraft_core::chunks::ChunkError::ChunkNotResident
        ))
    );
    assert!(queue.is_empty());
}

#[test]
fn fluid_block_batch_commits_block_writes_and_tick_group_together() {
    use rustcraft_core::{
        chunks::{BlockQuery, ChunkBlockWrite, ChunkStore, ChunkStoreConfig},
        fluids::{FluidTickQueue, FluidTickRequest, commit_fluid_block_batch},
        world::ChunkPos,
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let changed = BlockPos::new(2, 40, 3);
    let mut queue = FluidTickQueue::new().unwrap();
    let writes = [ChunkBlockWrite::new(changed, state(3, 0))];
    let requests = [FluidTickRequest::new(changed, 8, 5, 0)];

    assert_eq!(
        commit_fluid_block_batch(&mut chunks, &mut queue, &writes, &requests),
        Ok(1)
    );
    assert_eq!(
        chunks.resident_block(handle, changed),
        Ok(BlockQuery::Loaded(state(3, 0)))
    );
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.next_due(5).unwrap().position, changed);
}

#[test]
fn fluid_change_plan_overlays_the_pending_edit_and_stationary_neighbors() {
    use rustcraft_core::fluids::plan_fluid_change;

    let changed = BlockPos::new(8, 40, 8);
    let neighbor = BlockPos::new(9, 40, 8);
    let plan = plan_fluid_change(changed, state(9, 2), 30, true, |position| {
        (position == neighbor).then_some(state(11, 3))
    })
    .unwrap();

    assert_eq!(plan.ticks().len(), 2);
    assert_eq!(plan.writes().len(), 2);
    assert!(plan.ticks().iter().any(|request| {
        request.position == changed && request.block_id == 8 && request.due_tick == 35
    }));
    assert!(plan.ticks().iter().any(|request| {
        request.position == neighbor && request.block_id == 10 && request.due_tick == 60
    }));
    assert!(
        plan.writes()
            .iter()
            .any(|write| { write.position == changed && write.state == state(8, 2) })
    );
    assert!(
        plan.writes()
            .iter()
            .any(|write| { write.position == neighbor && write.state == state(10, 3) })
    );
}

#[test]
fn fluid_change_plan_reports_tick_overflow_before_any_commit() {
    use rustcraft_core::fluids::{FluidPlanError, plan_fluid_change};

    let changed = BlockPos::new(8, 40, 8);
    assert_eq!(
        plan_fluid_change(changed, state(8, 0), u64::MAX, true, |_| None),
        Err(FluidPlanError::TickOverflow)
    );
}

#[test]
fn fluid_tick_batch_replaces_the_consumed_tick_at_full_capacity() {
    use rustcraft_core::{
        chunks::{ChunkBlockWrite, ChunkStore, ChunkStoreConfig},
        fluids::{FluidTickQueue, FluidTickRequest, commit_fluid_tick_batch},
        world::ChunkPos,
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut queue = FluidTickQueue::new().unwrap();
    let consumed_position = BlockPos::new(2, 40, 3);
    queue.schedule(consumed_position, 8, 1).unwrap();
    let consumed = queue.next_due(1).unwrap();
    for index in 1..FluidTickQueue::CAPACITY {
        queue
            .schedule(BlockPos::new(index as i32, 60, 0), 10, index as u64 + 1)
            .unwrap();
    }
    let replacement = BlockPos::new(3, 40, 3);

    assert_eq!(
        commit_fluid_tick_batch(
            &mut chunks,
            &mut queue,
            consumed,
            &[ChunkBlockWrite::new(consumed_position, state(9, 0))],
            &[FluidTickRequest::new(replacement, 8, 6, 0)],
        ),
        Ok(1)
    );
    assert_eq!(queue.len(), FluidTickQueue::CAPACITY);
    assert!(!queue.iter().any(|tick| tick.position == consumed_position));
    assert!(queue.iter().any(|tick| tick.position == replacement));
    assert_eq!(
        chunks.resident_block(handle, consumed_position),
        Ok(rustcraft_core::chunks::BlockQuery::Loaded(state(9, 0)))
    );
}

#[test]
fn fluid_tick_batch_rejects_excess_outputs_without_consuming_or_editing() {
    use rustcraft_core::{
        chunks::{BlockQuery, ChunkBlockWrite, ChunkStore, ChunkStoreConfig},
        fluids::{
            FluidCommitError, FluidQueueError, FluidTickQueue, FluidTickRequest,
            commit_fluid_tick_batch,
        },
        world::ChunkPos,
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let handle = chunks.request_chunk(ChunkPos::new(0, 0)).unwrap();
    let mut queue = FluidTickQueue::new().unwrap();
    let consumed_position = BlockPos::new(2, 40, 3);
    queue.schedule(consumed_position, 8, 1).unwrap();
    let consumed = queue.next_due(1).unwrap();
    for index in 1..FluidTickQueue::CAPACITY {
        queue
            .schedule(BlockPos::new(index as i32, 60, 0), 10, index as u64 + 1)
            .unwrap();
    }
    let before = queue.iter().collect::<Vec<_>>();

    assert_eq!(
        commit_fluid_tick_batch(
            &mut chunks,
            &mut queue,
            consumed,
            &[ChunkBlockWrite::new(consumed_position, state(9, 0))],
            &[
                FluidTickRequest::new(BlockPos::new(3, 40, 3), 8, 6, 0),
                FluidTickRequest::new(BlockPos::new(4, 40, 3), 10, 6, 0),
            ],
        ),
        Err(FluidCommitError::Queue(FluidQueueError::Full))
    );
    assert_eq!(queue.iter().collect::<Vec<_>>(), before);
    assert_eq!(
        chunks.resident_block(handle, consumed_position),
        Ok(BlockQuery::Loaded(state(0, 0)))
    );
}

#[test]
fn fluid_tick_batch_storage_failure_preserves_consumed_tick_and_queue() {
    use rustcraft_core::{
        chunks::{ChunkBlockWrite, ChunkError, ChunkStore, ChunkStoreConfig},
        fluids::{FluidCommitError, FluidTickQueue, FluidTickRequest, commit_fluid_tick_batch},
    };

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 1, 16 * 16 * 16 * 2, 1)).unwrap();
    let mut queue = FluidTickQueue::new().unwrap();
    let consumed_position = BlockPos::new(2, 40, 3);
    queue.schedule(consumed_position, 8, 1).unwrap();
    let consumed = queue.next_due(1).unwrap();
    let before = queue.iter().collect::<Vec<_>>();

    assert_eq!(
        commit_fluid_tick_batch(
            &mut chunks,
            &mut queue,
            consumed,
            &[ChunkBlockWrite::new(consumed_position, state(9, 0))],
            &[FluidTickRequest::new(BlockPos::new(3, 40, 3), 8, 6, 0)],
        ),
        Err(FluidCommitError::Chunk(ChunkError::ChunkNotResident))
    );
    assert_eq!(queue.iter().collect::<Vec<_>>(), before);
}
