use rustcraft_save_anvil::{
    CompressionLimits, LegacyPlayerInventory, LegacyPlayerItemStack, LegacyPlayerMotionState,
    LegacyPlayerSaveState, NbtLimits, Tag, TagType, build_legacy_player_save_dat,
    build_legacy_player_state_dat, parse_legacy_player_motion_state,
    parse_legacy_player_save_state,
};

#[test]
fn player_motion_state_roundtrips_the_original_152_nbt_shapes() {
    let expected = LegacyPlayerMotionState {
        position: [-204.5, 61.83615999806403, -151.5],
        motion: [0.0, -0.06723200156593326, 0.0],
        rotation: [0.6, -0.3],
        on_ground: false,
        fall_distance: 0.059_040_003,
    };

    let encoded =
        build_legacy_player_state_dat(expected, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap();
    let decoded = rustcraft_save_anvil::decompress(
        &encoded,
        rustcraft_save_anvil::CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let document = rustcraft_save_anvil::decode(&decoded, NbtLimits::DEFAULT).unwrap();

    assert_eq!(
        parse_legacy_player_motion_state(&document).unwrap(),
        expected
    );
}

#[test]
fn player_motion_state_rejects_non_finite_values() {
    let invalid = LegacyPlayerMotionState {
        position: [f64::NAN, 0.0, 0.0],
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: true,
        fall_distance: 0.0,
    };
    assert!(
        build_legacy_player_state_dat(invalid, NbtLimits::DEFAULT, CompressionLimits::DEFAULT,)
            .is_err()
    );
}

#[test]
fn player_save_state_roundtrips_hotbar_and_selected_slot_with_vanilla_nbt_types() {
    let motion = LegacyPlayerMotionState {
        position: [-204.5, 61.0, -151.5],
        motion: [0.0; 3],
        rotation: [90.0, -15.0],
        on_ground: true,
        fall_distance: 0.0,
    };
    let inventory = LegacyPlayerInventory {
        slots: [
            Some(LegacyPlayerItemStack {
                item_id: 1,
                count: 64,
                damage: 0,
            }),
            None,
            None,
            None,
            Some(LegacyPlayerItemStack {
                item_id: 12,
                count: 7,
                damage: 2,
            }),
            None,
            None,
            None,
            Some(LegacyPlayerItemStack {
                item_id: 16,
                count: 1,
                damage: 0,
            }),
        ],
        selected_slot: 8,
    };
    let expected = LegacyPlayerSaveState {
        motion,
        inventory: Some(inventory),
    };

    let encoded =
        build_legacy_player_save_dat(expected, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap();
    let decoded = rustcraft_save_anvil::decompress(
        &encoded,
        rustcraft_save_anvil::CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let document = rustcraft_save_anvil::decode(&decoded, NbtLimits::DEFAULT).unwrap();
    let Tag::Compound(fields) = &document.payload else {
        panic!("player root is not a compound");
    };
    let inventory_tag = fields
        .iter()
        .find(|field| name_is(&field.name, "Inventory"))
        .unwrap();
    let Tag::List {
        element_type: TagType::Compound,
        values,
    } = &inventory_tag.payload
    else {
        panic!("Inventory is not a compound list");
    };
    assert_eq!(values.len(), 3);
    let Tag::Compound(stack_fields) = &values[0] else {
        panic!("Inventory entry is not a compound");
    };
    assert!(matches!(field(stack_fields, "Slot"), &Tag::Byte(0)));
    assert!(matches!(field(stack_fields, "id"), &Tag::Short(1)));
    assert!(matches!(field(stack_fields, "Count"), &Tag::Byte(64)));
    assert!(matches!(field(stack_fields, "Damage"), &Tag::Short(0)));
    let selected = fields
        .iter()
        .find(|field| name_is(&field.name, "SelectedItemSlot"))
        .unwrap();
    assert!(matches!(selected.payload, Tag::Int(8)));
    assert_eq!(parse_legacy_player_save_state(&document).unwrap(), expected);
}

#[test]
fn player_inventory_rejects_duplicate_hotbar_slots_and_invalid_selection() {
    let motion = LegacyPlayerMotionState {
        position: [0.5, 64.0, 0.5],
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: true,
        fall_distance: 0.0,
    };
    let stack = LegacyPlayerItemStack {
        item_id: 1,
        count: 1,
        damage: 0,
    };
    let state = LegacyPlayerSaveState {
        motion,
        inventory: Some(LegacyPlayerInventory {
            slots: [Some(stack), None, None, None, None, None, None, None, None],
            selected_slot: 0,
        }),
    };
    let encoded =
        build_legacy_player_save_dat(state, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap();
    let decoded = rustcraft_save_anvil::decompress(
        &encoded,
        rustcraft_save_anvil::CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let mut document = rustcraft_save_anvil::decode(&decoded, NbtLimits::DEFAULT).unwrap();
    let Tag::Compound(root) = &mut document.payload else {
        panic!("player root is not a compound");
    };
    let inventory = root
        .iter_mut()
        .find(|field| name_is(&field.name, "Inventory"))
        .unwrap();
    let Tag::List { values, .. } = &mut inventory.payload else {
        panic!("Inventory is not a list");
    };
    let duplicate = values[0].clone();
    values.push(duplicate);

    assert!(parse_legacy_player_save_state(&document).is_err());
    assert!(
        build_legacy_player_save_dat(
            LegacyPlayerSaveState {
                inventory: Some(LegacyPlayerInventory {
                    selected_slot: 9,
                    ..state.inventory.unwrap()
                }),
                ..state
            },
            NbtLimits::DEFAULT,
            CompressionLimits::DEFAULT,
        )
        .is_err()
    );
}

#[test]
fn player_save_state_accepts_older_motion_only_records() {
    let motion = LegacyPlayerMotionState {
        position: [1.5, 65.0, -2.5],
        motion: [0.0; 3],
        rotation: [0.0; 2],
        on_ground: true,
        fall_distance: 0.0,
    };
    let encoded =
        build_legacy_player_state_dat(motion, NbtLimits::DEFAULT, CompressionLimits::DEFAULT)
            .unwrap();
    let decoded = rustcraft_save_anvil::decompress(
        &encoded,
        rustcraft_save_anvil::CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let document = rustcraft_save_anvil::decode(&decoded, NbtLimits::DEFAULT).unwrap();

    assert_eq!(
        parse_legacy_player_save_state(&document).unwrap(),
        LegacyPlayerSaveState {
            motion,
            inventory: None,
        }
    );
}

fn field<'a>(fields: &'a [rustcraft_save_anvil::NamedTag], name: &str) -> &'a Tag {
    fields
        .iter()
        .find(|field| name_is(&field.name, name))
        .map(|field| &field.payload)
        .unwrap()
}

fn name_is(name: &rustcraft_save_anvil::NbtString, expected: &str) -> bool {
    name.as_utf16().iter().copied().eq(expected.encode_utf16())
}
