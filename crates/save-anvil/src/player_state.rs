//! Versioned player motion fields used by the current generated-world slice.

use alloc::vec::Vec;

use crate::{
    CompressionError, CompressionKind, CompressionLimits, NamedTag, NbtError, NbtLimits, NbtString,
    Tag, TagType, compress, encode,
};

/// One item stack stored in the current nine-slot Creative hotbar slice.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyPlayerItemStack {
    /// Legacy item ID from the signed NBT `id` Short field.
    pub item_id: u16,
    /// Count from the signed NBT `Count` Byte field.
    pub count: u8,
    /// Legacy damage or block metadata from the NBT `Damage` Short field.
    pub damage: u16,
}

/// The hotbar and selected slot stored in the 1.5.2 player compound.
///
/// This current gameplay slice models slots 0 through 8. Vanilla's remaining
/// main inventory and armor slots are outside this structure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LegacyPlayerInventory {
    pub slots: [Option<LegacyPlayerItemStack>; 9],
    pub selected_slot: u8,
}

/// Player fields currently read and written by the generated Creative world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyPlayerSaveState {
    pub motion: LegacyPlayerMotionState,
    /// `None` means the source record predates inventory persistence.
    pub inventory: Option<LegacyPlayerInventory>,
}

/// The movement and camera fields captured from 1.5.2 `players/<name>.dat`.
///
/// This is the movement portion of a partial player record. The generated
/// Creative profile also stores its nine hotbar slots and selected slot in
/// [`LegacyPlayerSaveState`]; abilities, health, food, effects, UUID and the
/// remaining entity fields are not part of this conversion yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LegacyPlayerMotionState {
    pub position: [f64; 3],
    pub motion: [f64; 3],
    /// Yaw and pitch in degrees, in the legacy `Rotation` list order.
    pub rotation: [f32; 2],
    pub on_ground: bool,
    pub fall_distance: f32,
}

/// Invalid or incomplete legacy player motion data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LegacyPlayerMotionError {
    InvalidRoot,
    MissingField,
    DuplicateField,
    WrongFieldType,
    InvalidListShape,
    InvalidOnGround,
    InvalidFallDistance,
    InvalidItemId,
    InvalidItemCount,
    InvalidItemDamage,
    InvalidSelectedSlot,
    DuplicateInventorySlot,
    NonFinite,
    AllocationFailed,
    Nbt(NbtError),
    Compression(CompressionError),
}

/// Build a gzip-wrapped player compound containing the modeled movement
/// fields and, when present, the 1.5.2 `Inventory` and `SelectedItemSlot`
/// fields. Inventory entries use the vanilla `Slot` Byte, `id` Short,
/// `Count` Byte, and `Damage` Short types.
pub fn build_legacy_player_save_dat(
    state: LegacyPlayerSaveState,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, LegacyPlayerMotionError> {
    validate_state(state.motion)?;
    if let Some(inventory) = state.inventory {
        validate_inventory(inventory)?;
    }

    let mut fields = motion_fields(state.motion)?;
    if let Some(inventory) = state.inventory {
        fields
            .try_reserve_exact(2)
            .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
        fields.push(named("Inventory", inventory_tag(inventory)?));
        fields.push(named(
            "SelectedItemSlot",
            Tag::Int(i32::from(inventory.selected_slot)),
        ));
    }

    let document = NamedTag::new(NbtString::default(), Tag::Compound(fields));
    let encoded = encode(&document, nbt_limits).map_err(LegacyPlayerMotionError::Nbt)?;
    compress(&encoded, CompressionKind::Gzip, compression_limits)
        .map_err(LegacyPlayerMotionError::Compression)
}

/// Read the modeled movement fields and optional hotbar from one decoded
/// player root. Older RustCraft records without inventory fields remain valid.
pub fn parse_legacy_player_save_state(
    document: &NamedTag,
) -> Result<LegacyPlayerSaveState, LegacyPlayerMotionError> {
    Ok(LegacyPlayerSaveState {
        motion: parse_legacy_player_motion_state(document)?,
        inventory: parse_legacy_player_inventory(document)?,
    })
}

/// Read hotbar slots 0 through 8 and `SelectedItemSlot` from a decoded 1.5.2
/// player root. Other vanilla inventory slot indices are ignored by this
/// gameplay slice.
pub fn parse_legacy_player_inventory(
    document: &NamedTag,
) -> Result<Option<LegacyPlayerInventory>, LegacyPlayerMotionError> {
    let Tag::Compound(fields) = &document.payload else {
        return Err(LegacyPlayerMotionError::InvalidRoot);
    };
    let inventory_tag = optional_field(fields, "Inventory")?;
    let selected_tag = optional_field(fields, "SelectedItemSlot")?;
    if inventory_tag.is_none() && selected_tag.is_none() {
        return Ok(None);
    }

    let selected_slot = match selected_tag {
        None => 0,
        Some(Tag::Int(value)) => {
            u8::try_from(*value).map_err(|_| LegacyPlayerMotionError::InvalidSelectedSlot)?
        }
        Some(_) => return Err(LegacyPlayerMotionError::WrongFieldType),
    };
    if usize::from(selected_slot) >= 9 {
        return Err(LegacyPlayerMotionError::InvalidSelectedSlot);
    }

    let mut slots = [None; 9];
    if let Some(inventory_tag) = inventory_tag {
        let Tag::List {
            element_type: TagType::Compound,
            values,
        } = inventory_tag
        else {
            return Err(LegacyPlayerMotionError::WrongFieldType);
        };
        for value in values {
            let Tag::Compound(stack_fields) = value else {
                return Err(LegacyPlayerMotionError::WrongFieldType);
            };
            let slot = match required_field(stack_fields, "Slot")? {
                Tag::Byte(value) => *value as u8,
                _ => return Err(LegacyPlayerMotionError::WrongFieldType),
            };
            if usize::from(slot) >= slots.len() {
                continue;
            }
            if slots[usize::from(slot)].is_some() {
                return Err(LegacyPlayerMotionError::DuplicateInventorySlot);
            }
            let item_id = match required_field(stack_fields, "id")? {
                Tag::Short(value) if *value > 0 => *value as u16,
                Tag::Short(_) => return Err(LegacyPlayerMotionError::InvalidItemId),
                _ => return Err(LegacyPlayerMotionError::WrongFieldType),
            };
            let count = match required_field(stack_fields, "Count")? {
                Tag::Byte(value) if *value > 0 => *value as u8,
                Tag::Byte(_) => return Err(LegacyPlayerMotionError::InvalidItemCount),
                _ => return Err(LegacyPlayerMotionError::WrongFieldType),
            };
            let damage = match required_field(stack_fields, "Damage")? {
                // Vanilla ItemStack.readNbt clamps a negative damage value to zero.
                Tag::Short(value) if *value < 0 => 0,
                Tag::Short(value) => *value as u16,
                _ => return Err(LegacyPlayerMotionError::WrongFieldType),
            };
            slots[usize::from(slot)] = Some(LegacyPlayerItemStack {
                item_id,
                count,
                damage,
            });
        }
    }

    Ok(Some(LegacyPlayerInventory {
        slots,
        selected_slot,
    }))
}

/// Build a gzip-wrapped 1.5.2 player compound containing the verified motion
/// fields `Pos`, `Motion`, `Rotation`, `OnGround`, and `FallDistance`.
pub fn build_legacy_player_state_dat(
    state: LegacyPlayerMotionState,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, LegacyPlayerMotionError> {
    validate_state(state)?;
    let fields = motion_fields(state)?;

    let document = NamedTag::new(NbtString::default(), Tag::Compound(fields));
    let encoded = encode(&document, nbt_limits).map_err(LegacyPlayerMotionError::Nbt)?;
    compress(&encoded, CompressionKind::Gzip, compression_limits)
        .map_err(LegacyPlayerMotionError::Compression)
}

fn motion_fields(state: LegacyPlayerMotionState) -> Result<Vec<NamedTag>, LegacyPlayerMotionError> {
    let mut fields = Vec::new();
    fields
        .try_reserve_exact(5)
        .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
    fields.push(named("Pos", double_list(&state.position)?));
    fields.push(named("Motion", double_list(&state.motion)?));
    fields.push(named("Rotation", float_list(&state.rotation)?));
    fields.push(named(
        "OnGround",
        Tag::Byte(if state.on_ground { 1 } else { 0 }),
    ));
    fields.push(named("FallDistance", Tag::Float(state.fall_distance)));
    Ok(fields)
}

fn validate_inventory(inventory: LegacyPlayerInventory) -> Result<(), LegacyPlayerMotionError> {
    if usize::from(inventory.selected_slot) >= inventory.slots.len() {
        return Err(LegacyPlayerMotionError::InvalidSelectedSlot);
    }
    for stack in inventory.slots.iter().flatten() {
        if stack.item_id == 0 || stack.item_id > i16::MAX as u16 {
            return Err(LegacyPlayerMotionError::InvalidItemId);
        }
        if stack.count == 0 || stack.count > i8::MAX as u8 {
            return Err(LegacyPlayerMotionError::InvalidItemCount);
        }
        if stack.damage > i16::MAX as u16 {
            return Err(LegacyPlayerMotionError::InvalidItemDamage);
        }
    }
    Ok(())
}

fn inventory_tag(inventory: LegacyPlayerInventory) -> Result<Tag, LegacyPlayerMotionError> {
    let entry_count = inventory.slots.iter().flatten().count();
    let mut values = Vec::new();
    values
        .try_reserve_exact(entry_count)
        .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
    for (slot, stack) in inventory.slots.iter().enumerate() {
        let Some(stack) = stack else {
            continue;
        };
        let mut fields = Vec::new();
        fields
            .try_reserve_exact(4)
            .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
        fields.push(named("Slot", Tag::Byte(slot as i8)));
        fields.push(named("id", Tag::Short(stack.item_id as i16)));
        fields.push(named("Count", Tag::Byte(stack.count as i8)));
        fields.push(named("Damage", Tag::Short(stack.damage as i16)));
        values.push(Tag::Compound(fields));
    }
    Ok(Tag::List {
        element_type: TagType::Compound,
        values,
    })
}

/// Read and strictly validate the motion fields from a decoded player root.
pub fn parse_legacy_player_motion_state(
    document: &NamedTag,
) -> Result<LegacyPlayerMotionState, LegacyPlayerMotionError> {
    let Tag::Compound(fields) = &document.payload else {
        return Err(LegacyPlayerMotionError::InvalidRoot);
    };
    let position = required_field(fields, "Pos")?;
    let motion = required_field(fields, "Motion")?;
    let rotation = required_field(fields, "Rotation")?;
    let on_ground = required_field(fields, "OnGround")?;
    let fall_distance = required_field(fields, "FallDistance")?;
    let state = LegacyPlayerMotionState {
        position: parse_double_list(position)?,
        motion: parse_double_list(motion)?,
        rotation: parse_float_list(rotation)?,
        on_ground: match on_ground {
            Tag::Byte(0) => false,
            Tag::Byte(1) => true,
            Tag::Byte(_) => return Err(LegacyPlayerMotionError::InvalidOnGround),
            _ => return Err(LegacyPlayerMotionError::WrongFieldType),
        },
        fall_distance: match fall_distance {
            Tag::Float(value) => *value,
            _ => return Err(LegacyPlayerMotionError::WrongFieldType),
        },
    };
    validate_state(state)?;
    Ok(state)
}

fn validate_state(state: LegacyPlayerMotionState) -> Result<(), LegacyPlayerMotionError> {
    if state.position.iter().any(|value| !value.is_finite())
        || state.motion.iter().any(|value| !value.is_finite())
        || state.rotation.iter().any(|value| !value.is_finite())
        || !state.fall_distance.is_finite()
    {
        return Err(LegacyPlayerMotionError::NonFinite);
    }
    if state.fall_distance < 0.0 {
        return Err(LegacyPlayerMotionError::InvalidFallDistance);
    }
    Ok(())
}

fn double_list(values: &[f64; 3]) -> Result<Tag, LegacyPlayerMotionError> {
    let mut tags = Vec::new();
    tags.try_reserve_exact(values.len())
        .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
    tags.extend(values.iter().copied().map(Tag::Double));
    Ok(Tag::List {
        element_type: TagType::Double,
        values: tags,
    })
}

fn float_list(values: &[f32; 2]) -> Result<Tag, LegacyPlayerMotionError> {
    let mut tags = Vec::new();
    tags.try_reserve_exact(values.len())
        .map_err(|_| LegacyPlayerMotionError::AllocationFailed)?;
    tags.extend(values.iter().copied().map(Tag::Float));
    Ok(Tag::List {
        element_type: TagType::Float,
        values: tags,
    })
}

fn parse_double_list(tag: &Tag) -> Result<[f64; 3], LegacyPlayerMotionError> {
    let Tag::List {
        element_type: TagType::Double,
        values,
    } = tag
    else {
        return Err(LegacyPlayerMotionError::WrongFieldType);
    };
    if values.len() != 3 {
        return Err(LegacyPlayerMotionError::InvalidListShape);
    }
    let mut output = [0.0; 3];
    for (output, tag) in output.iter_mut().zip(values) {
        let Tag::Double(value) = tag else {
            return Err(LegacyPlayerMotionError::WrongFieldType);
        };
        *output = *value;
    }
    Ok(output)
}

fn parse_float_list(tag: &Tag) -> Result<[f32; 2], LegacyPlayerMotionError> {
    let Tag::List {
        element_type: TagType::Float,
        values,
    } = tag
    else {
        return Err(LegacyPlayerMotionError::WrongFieldType);
    };
    if values.len() != 2 {
        return Err(LegacyPlayerMotionError::InvalidListShape);
    }
    let mut output = [0.0; 2];
    for (output, tag) in output.iter_mut().zip(values) {
        let Tag::Float(value) = tag else {
            return Err(LegacyPlayerMotionError::WrongFieldType);
        };
        *output = *value;
    }
    Ok(output)
}

fn required_field<'a>(
    fields: &'a [NamedTag],
    expected_name: &str,
) -> Result<&'a Tag, LegacyPlayerMotionError> {
    let mut found = None;
    for field in fields {
        if !nbt_name_is(&field.name, expected_name) {
            continue;
        }
        if found.is_some() {
            return Err(LegacyPlayerMotionError::DuplicateField);
        }
        found = Some(&field.payload);
    }
    found.ok_or(LegacyPlayerMotionError::MissingField)
}

fn optional_field<'a>(
    fields: &'a [NamedTag],
    expected_name: &str,
) -> Result<Option<&'a Tag>, LegacyPlayerMotionError> {
    let mut found = None;
    for field in fields {
        if !nbt_name_is(&field.name, expected_name) {
            continue;
        }
        if found.is_some() {
            return Err(LegacyPlayerMotionError::DuplicateField);
        }
        found = Some(&field.payload);
    }
    Ok(found)
}

fn named(name: &str, payload: Tag) -> NamedTag {
    NamedTag::new(NbtString::from_utf8(name), payload)
}

fn nbt_name_is(name: &NbtString, expected: &str) -> bool {
    name.as_utf16().len() == expected.len()
        && name
            .as_utf16()
            .iter()
            .zip(expected.bytes())
            .all(|(actual, expected)| *actual == u16::from(expected))
}
