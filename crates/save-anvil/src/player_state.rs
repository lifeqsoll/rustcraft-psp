//! Versioned player motion fields used by the current generated-world slice.

use alloc::vec::Vec;

use crate::{
    CompressionError, CompressionKind, CompressionLimits, NamedTag, NbtError, NbtLimits, NbtString,
    Tag, TagType, compress, encode,
};

/// The movement and camera fields captured from 1.5.2 `players/<name>.dat`.
///
/// This is intentionally a partial player record: inventory, abilities,
/// health, food, effects, UUID and the remaining entity fields are not part of
/// this conversion yet.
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
    NonFinite,
    AllocationFailed,
    Nbt(NbtError),
    Compression(CompressionError),
}

/// Build a gzip-wrapped 1.5.2 player compound containing the verified motion
/// fields `Pos`, `Motion`, `Rotation`, `OnGround`, and `FallDistance`.
pub fn build_legacy_player_state_dat(
    state: LegacyPlayerMotionState,
    nbt_limits: NbtLimits,
    compression_limits: CompressionLimits,
) -> Result<Vec<u8>, LegacyPlayerMotionError> {
    validate_state(state)?;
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

    let document = NamedTag::new(NbtString::default(), Tag::Compound(fields));
    let encoded = encode(&document, nbt_limits).map_err(LegacyPlayerMotionError::Nbt)?;
    compress(&encoded, CompressionKind::Gzip, compression_limits)
        .map_err(LegacyPlayerMotionError::Compression)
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
