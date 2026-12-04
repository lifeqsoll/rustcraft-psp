use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, LegacyWorldData, NbtLimits, NbtString, Tag, TagType,
    build_legacy_level_dat, build_legacy_player_dat, decode, decompress, legacy_session_lock_bytes,
};

fn named(name: &str, value: Tag) -> rustcraft_save_anvil::NamedTag {
    rustcraft_save_anvil::NamedTag::new(NbtString::from_utf8(name), value)
}

fn world_data() -> LegacyWorldData {
    LegacyWorldData {
        seed: 3,
        generator_name: NbtString::from_utf8("default"),
        generator_version: 1,
        generator_options: NbtString::default(),
        game_type: 1,
        map_features: true,
        spawn_x: -24,
        spawn_y: 65,
        spawn_z: 40,
        time: 17,
        day_time: 17,
        size_on_disk: 0,
        last_played: 1_700_000_000_123,
        level_name: NbtString::from_utf8("RustCraft test"),
        version: 19133,
        rain_time: 0,
        raining: false,
        thunder_time: 0,
        thundering: false,
        hardcore: false,
        allow_commands: false,
        initialized: true,
        game_rules: vec![named(
            "doTileDrops",
            Tag::String(NbtString::from_utf8("true")),
        )],
        player: Some(vec![named("OnGround", Tag::Byte(1))]),
    }
}

#[test]
fn level_and_player_files_are_gzip_wrapped_152_nbt_with_explicit_metadata() {
    let world = world_data();
    let player = world.player.clone().unwrap();
    let level_dat =
        build_legacy_level_dat(world, NbtLimits::DEFAULT, CompressionLimits::DEFAULT).unwrap();
    let player_dat = build_legacy_player_dat(
        player.clone(),
        NbtLimits::DEFAULT,
        CompressionLimits::DEFAULT,
    )
    .unwrap();

    for bytes in [&level_dat, &player_dat] {
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
    }
    let level_nbt = decompress(
        &level_dat,
        CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let player_nbt = decompress(
        &player_dat,
        CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let level = decode(&level_nbt, NbtLimits::DEFAULT).unwrap();
    let standalone_player = decode(&player_nbt, NbtLimits::DEFAULT).unwrap();

    let Tag::Compound(root_fields) = level.payload else {
        panic!("level.dat root is a compound");
    };
    let data = root_fields
        .iter()
        .find(|field| field.name == NbtString::from_utf8("Data"))
        .expect("Data root field");
    let Tag::Compound(data_fields) = &data.payload else {
        panic!("Data is a compound");
    };
    let field = |name: &str| {
        data_fields
            .iter()
            .find(|field| field.name == NbtString::from_utf8(name))
            .map(|field| &field.payload)
            .unwrap_or_else(|| panic!("missing Data.{name}"))
    };

    assert_eq!(field("RandomSeed"), &Tag::Long(3));
    assert_eq!(
        field("generatorName"),
        &Tag::String(NbtString::from_utf8("default"))
    );
    assert_eq!(field("generatorVersion"), &Tag::Int(1));
    assert_eq!(field("GameType"), &Tag::Int(1));
    assert_eq!(field("SpawnX"), &Tag::Int(-24));
    assert_eq!(field("SpawnY"), &Tag::Int(65));
    assert_eq!(field("SpawnZ"), &Tag::Int(40));
    assert_eq!(field("Time"), &Tag::Long(17));
    assert_eq!(field("DayTime"), &Tag::Long(17));
    assert_eq!(field("LastPlayed"), &Tag::Long(1_700_000_000_123));
    assert_eq!(field("version"), &Tag::Int(19133));
    assert_eq!(
        field("Player"),
        &Tag::Compound(vec![named("OnGround", Tag::Byte(1))])
    );
    assert_eq!(standalone_player.payload, Tag::Compound(player));
    assert_eq!(
        legacy_session_lock_bytes(0x0102_0304_0506_0708),
        [1, 2, 3, 4, 5, 6, 7, 8]
    );
    assert_eq!(TagType::Compound as u8, 10);
}

#[test]
fn world_data_rejects_unsupported_game_modes_and_non_string_game_rules() {
    let mut world = world_data();
    world.game_type = 3;
    assert!(matches!(
        build_legacy_level_dat(world, NbtLimits::DEFAULT, CompressionLimits::DEFAULT),
        Err(rustcraft_save_anvil::WorldMetadataBuildError::InvalidGameType(3))
    ));

    let mut world = world_data();
    world.game_rules[0].payload = Tag::Int(1);
    assert!(matches!(
        build_legacy_level_dat(world, NbtLimits::DEFAULT, CompressionLimits::DEFAULT),
        Err(rustcraft_save_anvil::WorldMetadataBuildError::InvalidGameRule)
    ));
}
