use rustcraft_core::blocks::BlockState;
use rustcraft_core::chunks::{BlockQuery, ChunkLifecycle, ChunkStore, ChunkStoreConfig};
use rustcraft_core::world::{BlockPos, ChunkPos};
use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, LegacySectionLightArrays, NamedTag, NbtLimits, RegionFile,
    RegionLimits, RegionWriteLimits, Tag, decode, decompress, export_chunk_block_arrays,
    import_region_chunk, prepare_chunk_write, rewrite_legacy_chunk_blocks_preserving_fields,
};

fn tag_name(tag: &NamedTag) -> String {
    String::from_utf16(tag.name.as_utf16()).expect("vanilla tag name is valid UTF-16")
}

fn payload_kind(tag: &Tag) -> &'static str {
    match tag {
        Tag::End => "End",
        Tag::Byte(_) => "Byte",
        Tag::Short(_) => "Short",
        Tag::Int(_) => "Int",
        Tag::Long(_) => "Long",
        Tag::Float(_) => "Float",
        Tag::Double(_) => "Double",
        Tag::ByteArray(_) => "ByteArray",
        Tag::String(_) => "String",
        Tag::List { .. } => "List",
        Tag::Compound(_) => "Compound",
        Tag::IntArray(_) => "IntArray",
    }
}

fn shape(tag: &Tag) -> String {
    match tag {
        Tag::ByteArray(values) => format!("ByteArray({})", values.len()),
        Tag::IntArray(values) => format!("IntArray({})", values.len()),
        Tag::List {
            element_type,
            values,
        } => format!("List({element_type:?},{})", values.len()),
        _ => payload_kind(tag).to_owned(),
    }
}

fn vanilla_level_fields(document: &NamedTag) -> &[NamedTag] {
    let Tag::Compound(root) = &document.payload else {
        panic!("vanilla chunk root must be a compound");
    };
    let level = root
        .iter()
        .find(|tag| tag_name(tag) == "Level")
        .expect("vanilla chunk has Level");
    let Tag::Compound(fields) = &level.payload else {
        panic!("vanilla Level must be a compound");
    };
    fields
}

fn vanilla_level_field<'a>(fields: &'a [NamedTag], name: &str) -> &'a Tag {
    fields
        .iter()
        .find(|field| tag_name(field) == name)
        .map(|field| &field.payload)
        .unwrap_or_else(|| panic!("vanilla Level has no {name}"))
}

fn vanilla_section_y(fields: &[NamedTag]) -> u8 {
    let y = fields
        .iter()
        .find(|field| tag_name(field) == "Y")
        .expect("section has Y");
    let Tag::Byte(y) = y.payload else {
        panic!("section Y is not a byte");
    };
    u8::try_from(y).expect("section Y is nonnegative")
}

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to a verified private Minecraft 1.5.2 save"]
fn reads_all_present_chunks_from_a_verified_vanilla_region() {
    let path = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("reference region file or directory path");
    let path = std::path::PathBuf::from(path);
    let path = if path.is_absolute() {
        path
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    };
    let paths = if path.is_dir() {
        let mut regions: Vec<_> = std::fs::read_dir(&path)
            .expect("list verified reference region directory")
            .map(|entry| entry.expect("read region directory entry").path())
            .filter(|entry| {
                entry
                    .extension()
                    .is_some_and(|extension| extension == "mca")
            })
            .collect();
        regions.sort();
        regions
    } else {
        vec![path.clone()]
    };
    assert!(
        !paths.is_empty(),
        "reference region directory contains no .mca files"
    );
    let mut chunks = 0usize;
    let mut largest = 0usize;
    let mut gzip_chunks = 0usize;
    let mut zlib_chunks = 0usize;
    let mut level_documents = 0usize;
    for path in paths {
        let bytes = std::fs::read(&path).expect("read reference region without modifying it");
        let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
        for z in 0..32 {
            for x in 0..32 {
                if let Some(chunk) = region.chunk(x, z).unwrap() {
                    match chunk.compression {
                        CompressionKind::Gzip => gzip_chunks += 1,
                        CompressionKind::Zlib => zlib_chunks += 1,
                    }
                    let data = decompress(
                        chunk.compressed_data,
                        chunk.compression,
                        CompressionLimits::DEFAULT,
                    )
                    .unwrap();
                    decode(&data, NbtLimits::DEFAULT).unwrap();
                    largest = largest.max(data.len());
                    chunks += 1;
                }
            }
        }
    }
    if path.is_dir()
        && let Some(world_dir) = path.parent()
    {
        for name in ["level.dat", "level.dat_old"] {
            let level_path = world_dir.join(name);
            if level_path.is_file() {
                let compressed = std::fs::read(&level_path)
                    .expect("read vanilla level metadata without modifying it");
                let data = decompress(
                    &compressed,
                    CompressionKind::Gzip,
                    CompressionLimits::DEFAULT,
                )
                .unwrap();
                decode(&data, NbtLimits::DEFAULT).unwrap();
                level_documents += 1;
            }
        }
    }
    assert!(chunks > 0);
    println!(
        "validated {chunks} chunks ({gzip_chunks} gzip, {zlib_chunks} zlib) and {level_documents} gzip level documents; largest decoded chunk NBT {largest} bytes; source {path:?}"
    );
}

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to a verified private Minecraft 1.5.2 save"]
fn reports_sanitized_vanilla_chunk_save_schema() {
    let source = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("reference region file or directory path");
    let source = std::path::PathBuf::from(source);
    let source = if source.is_absolute() {
        source
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source)
    };
    let region_path = if source.is_dir() {
        let mut regions: Vec<_> = std::fs::read_dir(source)
            .expect("list reference region directory")
            .map(|entry| entry.expect("read reference entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "mca"))
            .collect();
        regions.sort();
        regions.into_iter().next().expect("region file in fixture")
    } else {
        source
    };
    let bytes = std::fs::read(&region_path).expect("read verified save region read-only");
    let region = RegionFile::parse(&bytes, RegionLimits::DEFAULT).unwrap();
    for z in 0..32 {
        for x in 0..32 {
            let Some(record) = region.chunk(x, z).unwrap() else {
                continue;
            };
            let document = decode(
                &decompress(
                    record.compressed_data,
                    record.compression,
                    CompressionLimits::DEFAULT,
                )
                .unwrap(),
                NbtLimits::DEFAULT,
            )
            .unwrap();
            let Tag::Compound(root) = document.payload else {
                panic!("vanilla chunk root must be a compound");
            };
            let level = root
                .iter()
                .find(|tag| tag_name(tag) == "Level")
                .expect("vanilla chunk has Level");
            let Tag::Compound(level_fields) = &level.payload else {
                panic!("vanilla Level must be a compound");
            };
            let fields: Vec<_> = level_fields
                .iter()
                .map(|field| (tag_name(field), shape(&field.payload)))
                .collect();
            println!("Level fields: {fields:?}");
            let sections = level_fields
                .iter()
                .find(|field| tag_name(field) == "Sections")
                .expect("vanilla chunk has Sections");
            let Tag::List { values, .. } = &sections.payload else {
                panic!("vanilla Sections must be a list");
            };
            if let Some(Tag::Compound(section)) = values.first() {
                let fields: Vec<_> = section
                    .iter()
                    .map(|field| (tag_name(field), shape(&field.payload)))
                    .collect();
                println!("Section fields: {fields:?}");
            }
            assert!(fields.iter().any(|(name, _)| name == "xPos"));
            assert!(fields.iter().any(|(name, _)| name == "zPos"));
            assert!(fields.iter().any(|(name, _)| name == "Sections"));
            return;
        }
    }
    panic!("reference region contains no chunks");
}

#[test]
#[ignore = "requires RUSTCRAFT_REFERENCE_REGION_DIR or RUSTCRAFT_REFERENCE_REGION to point to a verified private Minecraft 1.5.2 save"]
fn rewrites_a_vanilla_chunk_in_memory_and_preserves_metadata_and_lighting() {
    let source = std::env::var_os("RUSTCRAFT_REFERENCE_REGION_DIR")
        .or_else(|| std::env::var_os("RUSTCRAFT_REFERENCE_REGION"))
        .expect("reference region file or directory path");
    let source = std::path::PathBuf::from(source);
    let source = if source.is_absolute() {
        source
    } else {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(source)
    };
    let region_path = if source.is_dir() {
        let mut regions: Vec<_> = std::fs::read_dir(source)
            .expect("list reference region directory")
            .map(|entry| entry.expect("read reference entry").path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "mca"))
            .collect();
        regions.sort();
        regions.into_iter().next().expect("region file in fixture")
    } else {
        source
    };
    let original_region_bytes =
        std::fs::read(&region_path).expect("read reference region without modifying it");
    let region_snapshot = original_region_bytes.clone();
    let region = RegionFile::parse(&region_snapshot, RegionLimits::DEFAULT).unwrap();

    let mut selected = None;
    'chunks: for z in 0..32 {
        for x in 0..32 {
            let Some(record) = region.chunk(x, z).unwrap() else {
                continue;
            };
            let document = decode(
                &decompress(
                    record.compressed_data,
                    record.compression,
                    CompressionLimits::DEFAULT,
                )
                .unwrap(),
                NbtLimits::DEFAULT,
            )
            .unwrap();
            let fields = vanilla_level_fields(&document);
            let Tag::Int(chunk_x) = vanilla_level_field(fields, "xPos") else {
                panic!("xPos is not an int");
            };
            let Tag::Int(chunk_z) = vanilla_level_field(fields, "zPos") else {
                panic!("zPos is not an int");
            };
            selected = Some((ChunkPos::new(*chunk_x, *chunk_z), document));
            break 'chunks;
        }
    }
    let (chunk_position, original_document) = selected.expect("vanilla region contains a chunk");
    let original_level_fields = vanilla_level_fields(&original_document);

    let mut chunks = ChunkStore::new(ChunkStoreConfig::new(1, 32, 32 * 8192, 1)).unwrap();
    let imported = import_region_chunk(&region_snapshot, chunk_position, &mut chunks).unwrap();
    for next in [ChunkLifecycle::MeshPending, ChunkLifecycle::Ready] {
        chunks.advance_lifecycle(imported.handle, next).unwrap();
    }
    let origin = chunk_position.block_origin().unwrap();
    let Tag::List {
        values: original_sections,
        ..
    } = vanilla_level_field(original_level_fields, "Sections")
    else {
        panic!("Sections is not a list");
    };
    let mut edit_position = None;
    let mut retained_block = None;
    'positions: for section in original_sections {
        let Tag::Compound(fields) = section else {
            panic!("section is not a compound");
        };
        let section_y = i32::from(vanilla_section_y(fields));
        for local_y in 0..16 {
            for local_z in 0..16 {
                for local_x in 0..16 {
                    let position = BlockPos::new(
                        origin.x + local_x,
                        section_y * 16 + local_y,
                        origin.z + local_z,
                    );
                    let BlockQuery::Loaded(state) =
                        chunks.resident_block(imported.handle, position).unwrap()
                    else {
                        panic!("imported section must be resident");
                    };
                    if state.raw() == 0 && edit_position.is_none() {
                        edit_position = Some(position);
                    } else if state.raw() != 0 && retained_block.is_none() {
                        retained_block = Some((position, state));
                    }
                    if edit_position.is_some() && retained_block.is_some() {
                        break 'positions;
                    }
                }
            }
        }
    }
    let edit_position =
        edit_position.expect("vanilla chunk contains an air cell in a saved section");
    let (retained_position, retained_state) =
        retained_block.expect("vanilla chunk contains a block");
    chunks
        .set_block(edit_position, BlockState::from_raw(1))
        .unwrap();

    let block_arrays = export_chunk_block_arrays(&chunks, imported.handle).unwrap();
    let rewritten = rewrite_legacy_chunk_blocks_preserving_fields(
        original_document.clone(),
        block_arrays,
        Vec::<LegacySectionLightArrays>::new(),
        NbtLimits::DEFAULT,
    )
    .unwrap();
    let rewritten_level_fields = vanilla_level_fields(&rewritten);
    let original_non_sections: Vec<_> = original_level_fields
        .iter()
        .filter(|field| tag_name(field) != "Sections")
        .cloned()
        .collect();
    let rewritten_non_sections: Vec<_> = rewritten_level_fields
        .iter()
        .filter(|field| tag_name(field) != "Sections")
        .cloned()
        .collect();
    assert_eq!(rewritten_non_sections, original_non_sections);

    let Tag::List {
        values: rewritten_sections,
        ..
    } = vanilla_level_field(rewritten_level_fields, "Sections")
    else {
        panic!("rewritten Sections is not a list");
    };
    assert_eq!(rewritten_sections.len(), original_sections.len());
    for original in original_sections {
        let Tag::Compound(original_fields) = original else {
            panic!("original section is not a compound");
        };
        let y = vanilla_section_y(original_fields);
        let rewritten = rewritten_sections
            .iter()
            .find_map(|section| match section {
                Tag::Compound(fields) if vanilla_section_y(fields) == y => Some(fields),
                _ => None,
            })
            .expect("rewritten section remains present");
        let original_preserved: Vec<_> = original_fields
            .iter()
            .filter(|field| !matches!(tag_name(field).as_str(), "Blocks" | "Data" | "Add"))
            .cloned()
            .collect();
        let rewritten_preserved: Vec<_> = rewritten
            .iter()
            .filter(|field| !matches!(tag_name(field).as_str(), "Blocks" | "Data" | "Add"))
            .cloned()
            .collect();
        assert_eq!(rewritten_preserved, original_preserved);
    }

    let encoded = rustcraft_save_anvil::encode(&rewritten, NbtLimits::DEFAULT).unwrap();
    let decoded = decode(&encoded, NbtLimits::DEFAULT).unwrap();
    let (region_position, local_position) = chunk_position.region_and_local();
    let plan = prepare_chunk_write(
        &region_snapshot,
        region_position,
        chunk_position,
        &decoded,
        4242,
        RegionWriteLimits::DEFAULT,
    )
    .unwrap();
    let mut copied_region = region_snapshot.clone();
    copied_region.extend_from_slice(plan.append_sectors());
    let header_offset = local_position.region_index() * 4;
    copied_region[header_offset..header_offset + 4].copy_from_slice(&plan.location_entry());
    let timestamp_offset = 4096 + header_offset;
    copied_region[timestamp_offset..timestamp_offset + 4].copy_from_slice(&plan.timestamp_entry());
    let copied_region_view = RegionFile::parse(&copied_region, RegionLimits::DEFAULT).unwrap();
    let record = copied_region_view
        .chunk(local_position.x(), local_position.z())
        .unwrap()
        .unwrap();
    assert_eq!(record.timestamp, 4242);

    let mut reloaded = ChunkStore::new(ChunkStoreConfig::new(1, 32, 32 * 8192, 1)).unwrap();
    let reloaded_chunk =
        import_region_chunk(&copied_region, chunk_position, &mut reloaded).unwrap();
    assert_eq!(
        reloaded
            .resident_block(reloaded_chunk.handle, edit_position)
            .unwrap(),
        BlockQuery::Loaded(BlockState::from_raw(1))
    );
    assert_eq!(
        reloaded
            .resident_block(reloaded_chunk.handle, retained_position)
            .unwrap(),
        BlockQuery::Loaded(retained_state)
    );
    assert_eq!(original_region_bytes, region_snapshot);
}
