use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rustcraft_core::chunks::{ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{ChunkPos, RegionPos};
use rustcraft_core::worldgen::LegacyWorldType;
use rustcraft_core::worldgen::terrain::LegacyOverworldGenerator;
use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, LegacyGeneratedChunkData, NbtLimits, NbtString, RegionFile,
    RegionLimits, RegionWriteLimits, Tag, build_legacy_generated_chunk_nbt, build_legacy_level_dat,
    build_legacy_player_dat, decode, decompress, export_chunk_block_arrays, import_region_chunk,
    legacy_152_block_light_properties, legacy_session_lock_bytes, prepare_chunk_write,
};

const WORLD_NAME: &str = "RustCraft disk roundtrip";
const WINDOW_ORIGIN: ChunkPos = ChunkPos::new(-1, -1);
const SAVED_CHUNK: ChunkPos = ChunkPos::new(0, 0);
const WORLD_CONFIG: ChunkStoreConfig = ChunkStoreConfig::new(9, 9 * 16, 9 * 16 * 8192, 0);
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TempWorld(PathBuf);

impl TempWorld {
    fn create() -> Self {
        let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock is after Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustcraft-world-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create isolated test directory");
        Self(path)
    }
}

impl Drop for TempWorld {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn generated_world_files_and_anvil_chunk_reload_from_a_host_directory() {
    let mut generator = LegacyOverworldGenerator::new(3, LegacyWorldType::Default).unwrap();
    let mut source = ChunkStore::new(WORLD_CONFIG).unwrap();
    let mut generated = Vec::new();
    let mut expected_saved_blocks = None;
    for local_z in 0..3 {
        for local_x in 0..3 {
            let position = ChunkPos::new(WINDOW_ORIGIN.x + local_x, WINDOW_ORIGIN.z + local_z);
            let handle = source.request_chunk(position).unwrap();
            generator
                .populate_chunk_store(&mut source, handle, position)
                .unwrap();
            for next in [
                ChunkLifecycle::Lighting,
                ChunkLifecycle::MeshPending,
                ChunkLifecycle::Ready,
            ] {
                source.advance_lifecycle(handle, next).unwrap();
            }
            generated.push(LegacyGeneratedChunkData {
                blocks: export_chunk_block_arrays(&source, handle).unwrap(),
                biomes: generator
                    .biome_ids_for_chunk(position.x, position.z)
                    .unwrap(),
            });
            if position == SAVED_CHUNK {
                expected_saved_blocks = Some(export_chunk_block_arrays(&source, handle).unwrap());
            }
        }
    }

    let mut opacity_by_block_id = [0_u8; 4096];
    for (block_id, opacity) in opacity_by_block_id.iter_mut().enumerate().skip(1) {
        if let Some(properties) = legacy_152_block_light_properties(block_id as u16) {
            *opacity = properties.light_opacity;
        }
    }
    let documents =
        build_legacy_generated_chunk_nbt(generated, 17, &opacity_by_block_id, NbtLimits::DEFAULT)
            .unwrap();
    let saved_document = documents
        .into_iter()
        .find(|document| chunk_position(document) == SAVED_CHUNK)
        .expect("generated Anvil document for selected chunk");

    let temp = TempWorld::create();
    let world_dir = temp.0.join("WORLD");
    let region_dir = world_dir.join("region");
    let player_dir = world_dir.join("players");
    let data_dir = world_dir.join("data");
    fs::create_dir_all(&region_dir).unwrap();
    fs::create_dir_all(&player_dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    let player_fields = vec![named("OnGround", Tag::Byte(1))];
    let level_dat = build_legacy_level_dat(
        world_data(player_fields.clone()),
        NbtLimits::DEFAULT,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let player_dat = build_legacy_player_dat(
        player_fields,
        NbtLimits::DEFAULT,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    fs::write(world_dir.join("level.dat"), level_dat).unwrap();
    fs::write(
        world_dir.join("session.lock"),
        legacy_session_lock_bytes(1_700_000_000_123),
    )
    .unwrap();
    fs::write(player_dir.join("OraclePlayer.dat"), player_dat).unwrap();

    let empty_region = vec![0; 8192];
    let plan = prepare_chunk_write(
        &empty_region,
        RegionPos::new(0, 0),
        SAVED_CHUNK,
        &saved_document,
        17,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    let mut region_bytes = empty_region;
    region_bytes.extend_from_slice(plan.append_sectors());
    let header_entry = plan.header_index() * 4;
    region_bytes[header_entry..header_entry + 4].copy_from_slice(&plan.location_entry());
    let timestamp_entry = 4096 + header_entry;
    region_bytes[timestamp_entry..timestamp_entry + 4].copy_from_slice(&plan.timestamp_entry());
    let region_path = region_dir.join("r.0.0.mca");
    fs::write(&region_path, region_bytes).unwrap();

    let reloaded_level = fs::read(world_dir.join("level.dat")).unwrap();
    let level_nbt = decompress(
        &reloaded_level,
        CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let level = decode(&level_nbt, NbtLimits::DEFAULT).unwrap();
    assert_eq!(
        field(field(&level.payload, "Data"), "RandomSeed"),
        &Tag::Long(3)
    );
    assert_eq!(
        field(field(&level.payload, "Data"), "LevelName"),
        &Tag::String(NbtString::from_utf8(WORLD_NAME))
    );
    assert!(matches!(
        field(&level.payload, "Data"),
        Tag::Compound(fields) if fields.iter().any(|child| child.name == NbtString::from_utf8("Player"))
    ));

    let reloaded_player = fs::read(player_dir.join("OraclePlayer.dat")).unwrap();
    let player_nbt = decompress(
        &reloaded_player,
        CompressionKind::Gzip,
        CompressionLimits::DEFAULT,
    )
    .unwrap();
    let player = decode(&player_nbt, NbtLimits::DEFAULT).unwrap();
    assert_eq!(field(&player.payload, "OnGround"), &Tag::Byte(1));
    assert_eq!(
        fs::read(world_dir.join("session.lock")).unwrap(),
        legacy_session_lock_bytes(1_700_000_000_123)
    );

    let loaded_region = fs::read(region_path).unwrap();
    let region = RegionFile::parse(&loaded_region, RegionLimits::DEFAULT).unwrap();
    let (_, local) = SAVED_CHUNK.region_and_local();
    assert!(region.chunk(local.x(), local.z()).unwrap().is_some());
    let mut reloaded_chunks = ChunkStore::new(ChunkStoreConfig::new(1, 16, 16 * 8192, 0)).unwrap();
    let imported = import_region_chunk(&loaded_region, SAVED_CHUNK, &mut reloaded_chunks).unwrap();
    assert!(imported.non_air_blocks > 0);
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        reloaded_chunks
            .advance_lifecycle(imported.handle, next)
            .unwrap();
    }
    assert_eq!(
        export_chunk_block_arrays(&reloaded_chunks, imported.handle).unwrap(),
        expected_saved_blocks.expect("saved chunk generated")
    );
}

fn world_data(
    player: Vec<rustcraft_save_anvil::NamedTag>,
) -> rustcraft_save_anvil::LegacyWorldData {
    rustcraft_save_anvil::LegacyWorldData {
        seed: 3,
        generator_name: NbtString::from_utf8("default"),
        generator_version: 1,
        generator_options: NbtString::default(),
        game_type: 1,
        map_features: true,
        spawn_x: 0,
        spawn_y: 65,
        spawn_z: 0,
        time: 17,
        day_time: 17,
        size_on_disk: 0,
        last_played: 1_700_000_000_123,
        level_name: NbtString::from_utf8(WORLD_NAME),
        version: 19133,
        rain_time: 0,
        raining: false,
        thunder_time: 0,
        thundering: false,
        hardcore: false,
        allow_commands: false,
        initialized: true,
        game_rules: Vec::new(),
        player: Some(player),
    }
}

fn named(name: &str, payload: Tag) -> rustcraft_save_anvil::NamedTag {
    rustcraft_save_anvil::NamedTag::new(NbtString::from_utf8(name), payload)
}

fn field<'a>(payload: &'a Tag, name: &str) -> &'a Tag {
    let Tag::Compound(fields) = payload else {
        panic!("expected compound before field {name}");
    };
    fields
        .iter()
        .find(|entry| entry.name == NbtString::from_utf8(name))
        .map(|entry| &entry.payload)
        .unwrap_or_else(|| panic!("missing field {name}"))
}

fn chunk_position(document: &rustcraft_save_anvil::NamedTag) -> ChunkPos {
    let level = field(&document.payload, "Level");
    let x = match field(level, "xPos") {
        Tag::Int(value) => *value,
        other => panic!("unexpected xPos tag: {other:?}"),
    };
    let z = match field(level, "zPos") {
        Tag::Int(value) => *value,
        other => panic!("unexpected zPos tag: {other:?}"),
    };
    ChunkPos::new(x, z)
}
