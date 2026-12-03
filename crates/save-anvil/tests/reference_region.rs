use rustcraft_save_anvil::{
    CompressionKind, CompressionLimits, NbtLimits, RegionFile, RegionLimits, decode, decompress,
};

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
