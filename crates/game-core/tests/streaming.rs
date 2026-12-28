use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunk_mesh::{ChunkMesh, ChunkMeshError};
use rustcraft_core::chunks::{
    ChunkError, ChunkLifecycle, ChunkStore, ChunkStoreConfig, GenerationOutcome,
};
use rustcraft_core::streaming::{
    ChunkWindow, ChunkWindowError, MeshReplacementError, MeshReplacementStage, StreamingRetryGate,
    StreamingStep, StreamingTransition, replace_mesh_set_with_rollback,
};
use rustcraft_core::world::{BlockPos, ChunkPos};

#[test]
fn radius_one_initial_window_loads_nine_chunks_in_z_major_order() {
    let window = ChunkWindow::new(1).unwrap();
    let mut loads = [ChunkPos::new(99, 99); 9];
    let mut evictions = [ChunkPos::new(99, 99); 9];
    let delta = window
        .plan(ChunkPos::new(-24, -22), &[], &mut loads, &mut evictions)
        .unwrap();

    assert_eq!(delta.desired_count, 9);
    assert_eq!(delta.load_count, 9);
    assert_eq!(delta.evict_count, 0);
    assert_eq!(
        loads,
        [
            ChunkPos::new(-25, -23),
            ChunkPos::new(-24, -23),
            ChunkPos::new(-23, -23),
            ChunkPos::new(-25, -22),
            ChunkPos::new(-24, -22),
            ChunkPos::new(-23, -22),
            ChunkPos::new(-25, -21),
            ChunkPos::new(-24, -21),
            ChunkPos::new(-23, -21),
        ]
    );
}

#[test]
fn one_chunk_step_reuses_six_and_loads_and_evicts_three() {
    let window = ChunkWindow::new(1).unwrap();
    let old = [
        ChunkPos::new(-25, -23),
        ChunkPos::new(-24, -23),
        ChunkPos::new(-23, -23),
        ChunkPos::new(-25, -22),
        ChunkPos::new(-24, -22),
        ChunkPos::new(-23, -22),
        ChunkPos::new(-25, -21),
        ChunkPos::new(-24, -21),
        ChunkPos::new(-23, -21),
    ];
    let mut loads = [ChunkPos::new(99, 99); 3];
    let mut evictions = [ChunkPos::new(99, 99); 3];
    let delta = window
        .plan(ChunkPos::new(-23, -22), &old, &mut loads, &mut evictions)
        .unwrap();

    assert_eq!(
        delta,
        rustcraft_core::streaming::ChunkWindowDelta {
            desired_count: 9,
            load_count: 3,
            evict_count: 3,
        }
    );
    assert_eq!(
        loads,
        [
            ChunkPos::new(-22, -23),
            ChunkPos::new(-22, -22),
            ChunkPos::new(-22, -21),
        ]
    );
    assert_eq!(
        evictions,
        [
            ChunkPos::new(-25, -23),
            ChunkPos::new(-25, -22),
            ChunkPos::new(-25, -21),
        ]
    );
}

#[test]
fn radius_two_window_one_axis_shift_loads_and_evicts_five_chunks() {
    let window = ChunkWindow::new(2).unwrap();
    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let mut current = Vec::new();
    for z in -2..=2 {
        for x in -2..=2 {
            current.push(ChunkPos::new(x, z));
        }
    }
    let mut loads = [ChunkPos::new(99, 99); 5];
    let mut evictions = [ChunkPos::new(88, 88); 5];

    let delta = window
        .plan(target, &current, &mut loads, &mut evictions)
        .unwrap();

    assert_eq!(delta.desired_count, 25);
    assert_eq!(delta.load_count, 5);
    assert_eq!(delta.evict_count, 5);
    assert_eq!(
        loads,
        core::array::from_fn(|index| { ChunkPos::new(3, index as i32 - 2) })
    );
    assert_eq!(
        evictions,
        core::array::from_fn(|index| { ChunkPos::new(-2, index as i32 - 2) })
    );

    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    assert_eq!(
        transition
            .plan_step(window, &current, &mut loads, &mut evictions, 10)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target,
            position: ChunkPos::new(3, -2),
            evict_count: 5,
        }
    );
}

#[test]
fn mesh_rebuild_scope_after_westward_window_shift_includes_only_changed_neighborhoods() {
    let window = ChunkWindow::new(2).unwrap();
    let old_center = ChunkPos::new(0, 0);
    let new_center = ChunkPos::new(-1, 0);
    let mut resident = Vec::new();
    for z in -2..=2 {
        for x in -2..=2 {
            resident.push(ChunkPos::new(x, z));
        }
        resident.push(ChunkPos::new(-3, z));
    }
    let mut actual = [ChunkPos::new(99, 99); 30];
    let count = window
        .mesh_rebuild_set(old_center, new_center, &resident, &mut actual)
        .unwrap();

    let mut expected = Vec::new();
    for z in -2..=2 {
        for x in [-2, 1, -3] {
            expected.push(ChunkPos::new(x, z));
        }
    }
    assert_eq!(&actual[..count], expected);
    assert_eq!(
        count, 15,
        "only the incoming column and two changed neighbor columns rebuild"
    );
    let mut undersized = [ChunkPos::new(99, 99); 14];
    assert_eq!(
        window.mesh_rebuild_set(old_center, new_center, &resident, &mut undersized),
        Err(ChunkWindowError::OutputCapacityTooSmall)
    );
    assert_eq!(undersized, [ChunkPos::new(99, 99); 14]);
    let reusable = resident
        .iter()
        .filter(|&&chunk| {
            window.contains(old_center, chunk)
                && window.contains(new_center, chunk)
                && !window.mesh_dependencies_changed(old_center, new_center, chunk)
        })
        .count();
    assert_eq!(
        reusable, 10,
        "the interior overlap keeps its existing meshes"
    );
}

#[test]
fn mesh_rebuild_scope_is_symmetric_for_all_cardinal_window_shifts() {
    let window = ChunkWindow::new(2).unwrap();
    for new_center in [
        ChunkPos::new(1, 0),
        ChunkPos::new(0, 1),
        ChunkPos::new(0, -1),
    ] {
        let old_center = ChunkPos::new(0, 0);
        let mut resident = Vec::new();
        for center in [old_center, new_center] {
            for z in -2..=2 {
                for x in -2..=2 {
                    let chunk = ChunkPos::new(center.x + x, center.z + z);
                    if !resident.contains(&chunk) {
                        resident.push(chunk);
                    }
                }
            }
        }
        let mut changed = [ChunkPos::new(99, 99); 30];
        let count = window
            .mesh_rebuild_set(old_center, new_center, &resident, &mut changed)
            .unwrap();

        assert_eq!(count, 15, "shift to {new_center:?}");
        for (index, &chunk) in changed[..count].iter().enumerate() {
            assert!(window.contains(new_center, chunk));
            assert!(window.mesh_dependencies_changed(old_center, new_center, chunk));
            assert!(!changed[..index].contains(&chunk));
        }
    }
}

#[test]
fn diagonal_player_travel_stages_one_chunk_edge_at_a_time() {
    let active = ChunkPos::new(-24, -21);
    let requested = ChunkPos::new(-23, -20);

    let first = ChunkWindow::next_center(active, requested);
    assert_eq!(first, ChunkPos::new(-23, -21));
    assert_eq!(ChunkWindow::next_center(first, requested), requested);
    assert_eq!(ChunkWindow::next_center(requested, requested), requested);
}

#[test]
fn collision_preload_from_outer_edge_uses_one_bounded_center_step() {
    let window = ChunkWindow::new(2).unwrap();
    let committed = ChunkPos::new(0, 0);
    let player_chunk = ChunkPos::new(-2, 0);
    let mut current = [ChunkPos::new(0, 0); 25];
    let mut index = 0;
    for z in -2..=2 {
        for x in -2..=2 {
            current[index] = ChunkPos::new(x, z);
            index += 1;
        }
    }
    let mut loads = [ChunkPos::new(99, 99); 5];
    let mut evictions = [ChunkPos::new(88, 88); 5];

    assert!(window.contains(committed, player_chunk));
    assert_eq!(
        window.plan(player_chunk, &current, &mut loads, &mut evictions),
        Err(ChunkWindowError::OutputCapacityTooSmall)
    );

    let preload_center = ChunkWindow::next_center_for_preload(committed, player_chunk);
    assert_eq!(preload_center, ChunkPos::new(-1, 0));
    let delta = window
        .plan(preload_center, &current, &mut loads, &mut evictions)
        .unwrap();
    assert_eq!(delta.load_count, 5);
    assert_eq!(delta.evict_count, 5);
    assert!(loads.iter().all(|position| position.x == -3));
}

#[test]
fn window_membership_uses_signed_chunk_coordinates() {
    let window = ChunkWindow::new(1).unwrap();
    let center = ChunkPos::new(-24, -21);

    assert!(window.contains(center, ChunkPos::new(-25, -20)));
    assert!(window.contains(center, ChunkPos::new(-23, -22)));
    assert!(!window.contains(center, ChunkPos::new(-22, -21)));
    assert!(!window.contains(center, ChunkPos::new(-24, -23)));
}

#[test]
fn player_block_coordinates_use_euclidean_chunk_boundaries() {
    assert_eq!(
        BlockPos::new(-369, 0, -337).chunk(),
        ChunkPos::new(-24, -22)
    );
    assert_eq!(
        BlockPos::new(-368, 0, -336).chunk(),
        ChunkPos::new(-23, -21)
    );
    assert_eq!(
        BlockPos::new(-384, 0, -352).chunk(),
        ChunkPos::new(-24, -22)
    );
}

#[test]
fn unchanged_center_requests_nothing_and_keeps_all_residents() {
    let window = ChunkWindow::new(0).unwrap();
    let current = [ChunkPos::new(-24, -22)];
    let mut loads = [ChunkPos::new(5, 5); 1];
    let mut evictions = [ChunkPos::new(5, 5); 1];
    let delta = window
        .plan(
            ChunkPos::new(-24, -22),
            &current,
            &mut loads,
            &mut evictions,
        )
        .unwrap();

    assert_eq!(delta.desired_count, 1);
    assert_eq!(delta.load_count, 0);
    assert_eq!(delta.evict_count, 0);
    assert_eq!(loads[0], ChunkPos::new(5, 5));
    assert_eq!(evictions[0], ChunkPos::new(5, 5));
}

#[test]
fn buffer_errors_and_coordinate_overflow_leave_outputs_unchanged() {
    let window = ChunkWindow::new(1).unwrap();
    let mut loads = [ChunkPos::new(99, 99); 2];
    let mut evictions = [ChunkPos::new(88, 88); 2];
    assert_eq!(
        window.plan(ChunkPos::new(0, 0), &[], &mut loads, &mut evictions),
        Err(ChunkWindowError::OutputCapacityTooSmall)
    );
    assert_eq!(loads, [ChunkPos::new(99, 99); 2]);
    assert_eq!(evictions, [ChunkPos::new(88, 88); 2]);
    assert_eq!(
        window.plan(
            ChunkPos::new(i32::MAX, 0),
            &[],
            &mut [ChunkPos::new(0, 0); 9],
            &mut [ChunkPos::new(0, 0); 9]
        ),
        Err(ChunkWindowError::CoordinateOverflow)
    );
    assert_eq!(ChunkWindow::new(5), Err(ChunkWindowError::RadiusOutOfRange));
}

#[test]
fn duplicate_residents_are_rejected_before_planning() {
    let window = ChunkWindow::new(0).unwrap();
    let duplicate = [ChunkPos::new(1, 2), ChunkPos::new(1, 2)];
    let mut loads = [ChunkPos::new(0, 0); 1];
    let mut evictions = [ChunkPos::new(0, 0); 2];
    assert_eq!(
        window.plan(ChunkPos::new(1, 2), &duplicate, &mut loads, &mut evictions),
        Err(ChunkWindowError::DuplicateCurrentPosition)
    );
}

#[test]
fn failed_transition_retries_after_twenty_ticks_and_can_be_reset() {
    let mut retry = StreamingRetryGate::default();

    assert!(!retry.should_wait(100));
    retry.schedule(100);
    assert!(retry.should_wait(100));
    assert!(retry.should_wait(119));
    assert!(!retry.should_wait(120));
    assert!(!retry.should_wait(120));

    retry.schedule(140);
    assert!(retry.should_wait(159));
    retry.reset();
    assert!(!retry.should_wait(159));
}

#[test]
fn failed_stream_load_uses_shared_executor_and_preserves_committed_center() {
    let start = ChunkPos::new(-1, 0);
    let target = ChunkPos::new(0, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];

    assert_eq!(
        transition
            .plan_step(window, &[start], &mut loads, &mut evictions, 100)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target,
            position: target,
            evict_count: 1,
        }
    );
    let mut called = false;
    assert!(
        !transition
            .execute_load(target, ChunkPos::new(1, 0), 100, || {
                called = true;
                Ok::<_, ()>(())
            })
            .unwrap()
    );
    assert!(!called);
    assert_eq!(
        transition.execute_load(target, target, 100, || {
            called = true;
            Err("injected region read failure")
        }),
        Err("injected region read failure")
    );
    assert!(called);
    assert_eq!(transition.committed_center(), start);
    assert_eq!(transition.blocked_position(), Some(target));
    assert!(!transition.commit(target));
    assert_eq!(
        transition
            .plan_step(window, &[start], &mut loads, &mut evictions, 119)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: target,
        }
    );
    assert_eq!(
        transition
            .plan_step(window, &[start], &mut loads, &mut evictions, 120)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target,
            position: target,
            evict_count: 1,
        }
    );
}

#[test]
fn failed_precommit_save_uses_shared_retry_gate() {
    let outgoing = ChunkPos::new(-1, 0);
    let target = ChunkPos::new(0, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(outgoing);
    transition.begin(target);
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];
    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 200,)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [outgoing]);

    assert_eq!(
        transition.finish_precommit(target, outgoing, 200, Err("dirty save failed")),
        Err("dirty save failed")
    );
    assert_eq!(transition.committed_center(), outgoing);
    assert_eq!(transition.blocked_position(), Some(outgoing));
    assert!(!transition.commit(target));
    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 219,)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: outgoing,
        }
    );
    assert!(matches!(
        transition
            .plan_step(
                window,
                &[outgoing, target],
                &mut loads,
                &mut evictions,
                220,
            )
            .unwrap(),
        StreamingStep::ReadyToCommit { center, .. } if center == target
    ));
}

#[test]
fn stream_precommit_cursor_advances_one_outgoing_chunk_at_a_time() {
    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let window = ChunkWindow::new(1).unwrap();
    let mut resident = Vec::new();
    for z in -1..=1 {
        for x in -1..=2 {
            resident.push(ChunkPos::new(x, z));
        }
    }
    let mut loads = [ChunkPos::new(99, 99); 9];
    let mut evictions = [ChunkPos::new(88, 88); 9];
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);

    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 3,
        }
    );
    assert_eq!(
        &evictions[..3],
        &[
            ChunkPos::new(-1, -1),
            ChunkPos::new(-1, 0),
            ChunkPos::new(-1, 1),
        ]
    );

    for expected_index in 0..3 {
        assert_eq!(
            transition.next_precommit_index(target, 3),
            Some(expected_index)
        );
        assert!(
            transition
                .finish_precommit(target, evictions[expected_index], 0, Ok::<(), ()>(()))
                .unwrap()
        );
        assert_eq!(
            transition
                .plan_step(window, &resident, &mut loads, &mut evictions, 0)
                .unwrap(),
            StreamingStep::ReadyToCommit {
                center: target,
                evict_count: 3,
            }
        );
    }
    assert_eq!(transition.next_precommit_index(target, 3), None);
    assert!(
        transition
            .preflight_meshes(target, || Ok::<(), ()>(()))
            .unwrap()
    );
    assert!(transition.commit(target));
    assert_eq!(transition.committed_center(), target);
}

#[test]
fn failed_stream_precommit_retries_the_same_outgoing_chunk() {
    let outgoing = ChunkPos::new(-1, 0);
    let target = ChunkPos::new(0, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(outgoing);
    transition.begin(target);
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];

    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 10)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(transition.next_precommit_index(target, 1), Some(0));
    assert_eq!(
        transition.finish_precommit(target, outgoing, 10, Err("save failed")),
        Err("save failed")
    );
    assert_eq!(transition.next_precommit_index(target, 1), None);

    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 30)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(transition.next_precommit_index(target, 1), Some(0));
}

#[test]
fn failed_transition_retry_deadline_saturates_at_the_tick_limit() {
    let mut retry = StreamingRetryGate::default();

    retry.schedule(u64::MAX - 5);
    assert!(retry.should_wait(u64::MAX - 1));
    assert!(!retry.should_wait(u64::MAX));
}

#[test]
fn transition_plan_loads_one_chunk_at_a_time_and_requires_preflight_before_commit() {
    let window = ChunkWindow::new(1).unwrap();
    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let mut resident = Vec::new();
    for z in -1..=1 {
        for x in -1..=1 {
            resident.push(ChunkPos::new(x, z));
        }
    }
    let mut loads = [ChunkPos::new(99, 99); 3];
    let mut evictions = [ChunkPos::new(88, 88); 3];

    let first = transition
        .plan_step(window, &resident, &mut loads, &mut evictions, 100)
        .unwrap();
    let StreamingStep::LoadChunk {
        center,
        position: failed_load,
        evict_count,
    } = first
    else {
        panic!("the target window must request its first missing chunk");
    };
    assert_eq!(center, target);
    assert_eq!(evict_count, 3);
    assert_eq!(failed_load, ChunkPos::new(2, -1));
    assert_eq!(
        evictions,
        [
            ChunkPos::new(-1, -1),
            ChunkPos::new(-1, 0),
            ChunkPos::new(-1, 1)
        ]
    );
    assert!(!transition.commit(target));

    transition.fail(failed_load, 100);
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 119)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: failed_load,
        }
    );
    assert_eq!(transition.committed_center(), start);
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 120)
            .unwrap(),
        first
    );

    resident.push(failed_load);
    let mut loaded = 1;
    loop {
        let step = transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 120)
            .unwrap();
        match step {
            StreamingStep::LoadChunk {
                center,
                position,
                evict_count,
            } => {
                assert_eq!(center, target);
                assert_eq!(evict_count, 3);
                resident.push(position);
                loaded += 1;
                assert!(loaded <= 3);
                assert_eq!(transition.committed_center(), start);
            }
            StreamingStep::ReadyToCommit {
                center,
                evict_count,
            } => {
                assert_eq!(center, target);
                assert_eq!(evict_count, 3);
                assert_eq!(loaded, 3);
                assert!(!transition.commit(target));
                assert_eq!(transition.committed_center(), start);
                assert!(
                    resident
                        .iter()
                        .any(|position| *position == ChunkPos::new(-1, 0))
                );
                resident.retain(|position| window.contains(target, *position));
                assert_eq!(resident.len(), 9);
                assert_eq!(
                    transition.preflight_meshes(target, || Ok::<_, ()>(())),
                    Ok(true)
                );
                assert!(transition.commit(target));
                break;
            }
            other => panic!("unexpected streaming step: {other:?}"),
        }
    }
    assert_eq!(transition.committed_center(), target);
}

#[test]
fn failed_target_mesh_preflight_keeps_chunks_resident_and_center_uncommitted() {
    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 2, 2 * 8192, 2)).unwrap();
    let old_handle = ready_empty_chunk(&mut chunks, start);
    let mut resident = [start, ChunkPos::new(99, 99)];
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(99, 99); 1];

    assert_eq!(
        transition
            .plan_step(window, &resident[..1], &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::LoadChunk {
            center: target,
            position: target,
            evict_count: 1,
        }
    );
    let target_handle = ready_empty_chunk(&mut chunks, target);
    chunks
        .set_block(BlockPos::new(17, 1, 1), BlockState::from_raw(18))
        .unwrap();
    resident[1] = target;

    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [start]);
    assert_eq!(
        transition.preflight_meshes(target, || {
            ChunkMesh::build(&chunks, target_handle, 0, 8192).map(|_| ())
        }),
        Err(ChunkMeshError::UnsupportedBlockState(BlockState::from_raw(
            18
        )))
    );
    assert!(!transition.commit(target));
    assert_eq!(transition.committed_center(), start);
    assert_eq!(chunks.position(old_handle), Ok(start));
    assert_eq!(chunks.position(target_handle), Ok(target));
}

#[test]
fn failed_window_mesh_upload_restores_old_meshes_and_leaves_eviction_for_retry() {
    use std::cell::RefCell;

    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let resident = [start, target];
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(99, 99); 1];
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [start]);
    assert_eq!(
        transition.preflight_meshes(target, || Ok::<_, ()>(())),
        Ok(true)
    );

    let visible_meshes = RefCell::new(vec!["old-window"]);
    let operations = RefCell::new(Vec::new());
    let replacement = transition.execute_mesh_commit(target, start, 10, |stage| match stage {
        MeshReplacementStage::Replace => {
            operations
                .borrow_mut()
                .push("release-old-and-upload-target");
            visible_meshes.borrow_mut().clear();
            visible_meshes.borrow_mut().push("partial-target");
            Err("target upload failed")
        }
        MeshReplacementStage::Commit => {
            operations.borrow_mut().push("evict-outgoing");
            Ok(())
        }
        MeshReplacementStage::Restore => {
            operations
                .borrow_mut()
                .push("clear-partial-and-restore-old");
            visible_meshes.borrow_mut().clear();
            visible_meshes.borrow_mut().push("old-window");
            Ok(())
        }
    });

    assert_eq!(
        replacement,
        Err(MeshReplacementError::Replace("target upload failed"))
    );
    assert_eq!(visible_meshes.into_inner(), ["old-window"]);
    assert_eq!(
        operations.into_inner(),
        [
            "release-old-and-upload-target",
            "clear-partial-and-restore-old"
        ]
    );
    assert_eq!(resident, [start, target]);
    assert_eq!(transition.committed_center(), start);
    assert!(!transition.commit(target));
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 10)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: start,
        }
    );
}

#[test]
fn successful_window_mesh_replacement_does_not_restore_the_old_set() {
    use std::cell::Cell;

    let start = ChunkPos::new(0, 0);
    let target = ChunkPos::new(1, 0);
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let resident = [start, target];
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(99, 99); 1];
    assert!(matches!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit { center, .. } if center == target
    ));
    assert_eq!(
        transition.preflight_meshes(target, || Ok::<_, ()>(())),
        Ok(true)
    );

    let restored = Cell::new(false);
    let committed = Cell::new(false);
    let result = transition.execute_mesh_commit(target, start, 1, |stage| match stage {
        MeshReplacementStage::Replace => Ok::<_, ()>(()),
        MeshReplacementStage::Commit => {
            committed.set(true);
            Ok(())
        }
        MeshReplacementStage::Restore => {
            restored.set(true);
            Ok(())
        }
    });

    assert_eq!(result, Ok(true));
    assert_eq!(transition.committed_center(), target);
    assert!(committed.get());
    assert!(!restored.get());
}

#[test]
fn failed_atomic_eviction_restores_old_meshes_and_blocks_center_commit() {
    use std::cell::RefCell;

    let start = ChunkPos::new(-1, 0);
    let target = ChunkPos::new(0, 0);
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 2, 16_384, 2)).unwrap();
    let old_handle = ready_empty_chunk(&mut chunks, start);
    let target_handle = ready_empty_chunk(&mut chunks, target);
    chunks.mark_dirty(old_handle).unwrap();
    let window = ChunkWindow::new(0).unwrap();
    let mut transition = StreamingTransition::new(start);
    transition.begin(target);
    let resident = [start, target];
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(99, 99); 1];
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 0)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(
        transition.preflight_meshes(target, || Ok::<_, ()>(())),
        Ok(true)
    );

    let visible_meshes = RefCell::new(vec!["old-window"]);
    let result = transition.execute_mesh_commit(target, start, 5, |stage| match stage {
        MeshReplacementStage::Replace => {
            visible_meshes.borrow_mut().clear();
            visible_meshes.borrow_mut().push("target-window");
            Ok(())
        }
        MeshReplacementStage::Commit => chunks
            .evict_clean_many(&[start])
            .map_err(|_| "outgoing chunk is not evictable"),
        MeshReplacementStage::Restore => {
            visible_meshes.borrow_mut().clear();
            visible_meshes.borrow_mut().push("old-window");
            Ok(())
        }
    });

    assert_eq!(
        result,
        Err(MeshReplacementError::Commit(
            "outgoing chunk is not evictable"
        ))
    );
    assert_eq!(visible_meshes.into_inner(), ["old-window"]);
    assert_eq!(chunks.position(old_handle), Ok(start));
    assert_eq!(chunks.position(target_handle), Ok(target));
    assert_eq!(chunks.resident_chunk_count(), 2);
    assert_eq!(transition.committed_center(), start);
    assert_eq!(transition.blocked_position(), Some(start));
    assert!(!transition.commit(target));
    assert_eq!(
        transition
            .plan_step(window, &resident, &mut loads, &mut evictions, 5)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: start,
        }
    );
}

#[test]
fn failed_window_mesh_recovery_preserves_both_upload_and_restore_errors() {
    let result = replace_mesh_set_with_rollback(|stage| match stage {
        MeshReplacementStage::Replace => Err("target upload failed"),
        MeshReplacementStage::Commit => Ok(()),
        MeshReplacementStage::Restore => Err("old-window restore failed"),
    });

    assert_eq!(
        result,
        Err(MeshReplacementError::ReplaceAndRestore {
            replace: "target upload failed",
            restore: "old-window restore failed",
        })
    );
}

fn ready_empty_chunk(
    chunks: &mut ChunkStore,
    position: ChunkPos,
) -> rustcraft_core::chunks::ChunkHandle {
    let handle = chunks.request_chunk(position).unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, state).unwrap();
    }
    handle
}

#[test]
fn failed_dirty_chunk_save_keeps_transition_uncommitted_until_retry_succeeds() {
    let outgoing = ChunkPos::new(-1, 0);
    let target = ChunkPos::new(0, 0);
    let block = BlockPos::new(-1, 1, 1);
    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(2, 2, 2 * 8192, 2)).unwrap();
    let handle = chunks.request_chunk(outgoing).unwrap();
    chunks.enqueue_generation(handle).unwrap();
    let job = chunks.take_generation_job().unwrap();
    chunks
        .finish_generation_job(job, GenerationOutcome::Succeeded)
        .unwrap();
    for state in [
        ChunkLifecycle::Lighting,
        ChunkLifecycle::MeshPending,
        ChunkLifecycle::Ready,
    ] {
        chunks.advance_lifecycle(handle, state).unwrap();
    }
    chunks.set_block(block, BlockState::from_raw(4)).unwrap();
    let target_handle = ready_empty_chunk(&mut chunks, target);
    let mut transition = StreamingTransition::new(outgoing);
    transition.begin(target);
    let window = ChunkWindow::new(0).unwrap();
    let mut loads = [ChunkPos::new(99, 99); 1];
    let mut evictions = [ChunkPos::new(88, 88); 1];
    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 100,)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    assert_eq!(evictions, [outgoing]);

    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.finish_save_failure(handle).unwrap();
    assert_eq!(
        transition.finish_precommit(target, outgoing, 100, Err(ChunkError::DirtyChunk)),
        Err(ChunkError::DirtyChunk)
    );

    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 119,)
            .unwrap(),
        StreamingStep::Waiting {
            center: target,
            blocked_position: outgoing,
        }
    );
    assert!(!transition.commit(target));
    assert_eq!(transition.committed_center(), outgoing);
    assert_eq!(chunks.position(handle), Ok(outgoing));
    assert!(chunks.is_dirty(handle).unwrap());
    assert_eq!(chunks.evict_clean(handle), Err(ChunkError::DirtyChunk));

    assert_eq!(
        transition
            .plan_step(window, &[outgoing, target], &mut loads, &mut evictions, 120,)
            .unwrap(),
        StreamingStep::ReadyToCommit {
            center: target,
            evict_count: 1,
        }
    );
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::EvictPending)
        .unwrap();
    chunks
        .advance_lifecycle(handle, ChunkLifecycle::Saving)
        .unwrap();
    chunks.mark_saved_after_commit(handle).unwrap();
    assert_eq!(
        transition.finish_precommit(target, outgoing, 120, Ok::<(), ChunkError>(())),
        Ok(true)
    );
    chunks.evict_clean(handle).unwrap();
    assert_eq!(
        transition.preflight_meshes(target, || Ok::<_, ()>(())),
        Ok(true)
    );
    assert!(transition.commit(target));
    assert_eq!(transition.committed_center(), target);
    assert_eq!(chunks.position(target_handle), Ok(target));
}

#[test]
fn startup_window_follows_saved_feet_across_signed_region_boundaries() {
    let window = ChunkWindow::new(2).unwrap();
    let mut loads = [ChunkPos::new(0, 0); 25];
    for (x, z, expected) in [
        (-512.01, 512.0, ChunkPos::new(-33, 32)),
        (511.99, -0.01, ChunkPos::new(31, -1)),
        (0.5, 0.5, ChunkPos::new(0, 0)),
    ] {
        let center = window.plan_startup(x, z, &mut loads).unwrap();
        assert_eq!(center, expected);
        for (i, p) in loads.iter().enumerate() {
            assert_eq!(
                *p,
                ChunkPos::new(expected.x + i as i32 % 5 - 2, expected.z + i as i32 / 5 - 2)
            );
        }
    }
    for bad in [f64::NAN, f64::INFINITY, i32::MAX as f64, i32::MIN as f64] {
        assert_eq!(
            window.plan_startup(bad, 0.0, &mut loads),
            Err(ChunkWindowError::CoordinateOverflow)
        );
    }
}
