use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, NamedTag, NbtLimits, RegionFile, RegionLimits, Tag, decode,
    decompress,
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
