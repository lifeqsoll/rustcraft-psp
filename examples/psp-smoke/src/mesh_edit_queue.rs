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

#[cfg(test)]
mod tests {
    use super::move_to_front;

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
}
