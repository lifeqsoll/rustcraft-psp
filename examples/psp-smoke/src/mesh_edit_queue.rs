/// Moves an existing item to the front of a fixed-size queue without allocating.
pub(crate) fn move_to_front<T: Copy + Eq>(items: &mut [T], target: T) -> bool {
    let Some(index) = items.iter().position(|item| *item == target) else {
        return false;
    };
    if index != 0 {
        items.copy_within(0..index, 1);
        items[0] = target;
    }
    true
}

/// Moves the requested work to the front in the supplied order without
/// allocating. Targets that are absent or repeated are ignored.
pub(crate) fn move_many_to_front<T: Copy + Eq>(items: &mut [T], targets: &[T]) -> usize {
    let mut front = 0;
    for target in targets {
        if items[..front].contains(target) {
            continue;
        }
        let Some(relative_index) = items[front..].iter().position(|item| item == target) else {
            continue;
        };
        let index = front + relative_index;
        if index != front {
            items.copy_within(front..index, front + 1);
            items[front] = *target;
        }
        front += 1;
    }
    front
}

pub(crate) fn pending_mesh_should_yield_to_edit<T: Copy + Eq>(
    pending: T,
    edit_dependencies: &[Option<T>],
) -> bool {
    !edit_dependencies.contains(&Some(pending))
}

/// Keeps progressive slices of one mesh on the same baked lightmap revision.
pub(crate) struct MeshLightmapSnapshot([u32; 256]);

impl MeshLightmapSnapshot {
    pub(crate) const fn capture(lightmap: &[u32; 256]) -> Self {
        Self(*lightmap)
    }

    pub(crate) const fn pixels(&self) -> &[u32; 256] {
        &self.0
    }
}

/// Whether an urgent section rebuild may consume another Y slice this frame.
pub(crate) const fn continue_priority_mesh_batch(
    is_priority_section: bool,
    elapsed_us: u64,
    completed_slices: u8,
    total_slices: u8,
    budget_us: u64,
) -> bool {
    is_priority_section
        && completed_slices > 0
        && completed_slices < total_slices
        && elapsed_us < budget_us
}

#[cfg(test)]
mod tests {
    use super::{
        MeshLightmapSnapshot, continue_priority_mesh_batch, move_many_to_front, move_to_front,
        pending_mesh_should_yield_to_edit,
    };

    #[test]
    fn prioritizes_an_existing_item_and_preserves_remaining_order() {
        let mut queue = [3, 5, 8, 13];

        assert!(move_to_front(&mut queue, 8));

        assert_eq!(queue, [8, 3, 5, 13]);
    }

    #[test]
    fn leaves_the_front_item_unchanged() {
        let mut queue = [3, 5, 8];

        assert!(move_to_front(&mut queue, 3));

        assert_eq!(queue, [3, 5, 8]);
    }

    #[test]
    fn reports_when_the_item_is_absent() {
        let mut queue = [3, 5, 8];

        assert!(!move_to_front(&mut queue, 13));

        assert_eq!(queue, [3, 5, 8]);
        assert!(!move_to_front::<u8>(&mut [], 1));
    }

    #[test]
    fn prioritizes_all_edit_dependencies_before_older_refreshes() {
        let mut queue = [10, 20, 30, 40, 50, 60];

        assert_eq!(move_many_to_front(&mut queue, &[40, 20, 60]), 3);

        assert_eq!(queue, [40, 20, 60, 10, 30, 50]);
    }

    #[test]
    fn multi_priority_queue_ignores_missing_and_duplicate_targets() {
        let mut queue = [10, 20, 30, 40];

        assert_eq!(move_many_to_front(&mut queue, &[30, 30, 99, 10]), 2);

        assert_eq!(queue, [30, 10, 20, 40]);
    }

    #[test]
    fn urgent_mesh_build_can_consume_more_slices_within_its_frame_budget() {
        assert!(continue_priority_mesh_batch(true, 3_999, 1, 16, 4_000));
        assert!(!continue_priority_mesh_batch(true, 4_000, 1, 16, 4_000));
        assert!(!continue_priority_mesh_batch(true, 1, 16, 16, 4_000));
        assert!(!continue_priority_mesh_batch(false, 1, 1, 16, 4_000));
    }

    #[test]
    fn unrelated_in_progress_mesh_yields_to_block_edit_dependencies() {
        let dependencies = [Some(4), Some(8), Some(12)];

        assert!(pending_mesh_should_yield_to_edit(2, &dependencies));
        assert!(!pending_mesh_should_yield_to_edit(8, &dependencies));
    }

    #[test]
    fn pending_mesh_yields_when_an_edit_has_no_dependency_match() {
        assert!(pending_mesh_should_yield_to_edit(3_u8, &[]));
    }

    #[test]
    fn progressive_mesh_keeps_its_captured_lightmap_when_world_time_changes() {
        let initial = [0x1020_3040; 256];
        let mut current = initial;
        let snapshot = MeshLightmapSnapshot::capture(&current);

        current.fill(0xa0b0_c0d0);

        assert_ne!(current, initial);
        assert_eq!(snapshot.pixels(), &initial);
    }
}
