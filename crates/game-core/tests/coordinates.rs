use rustcraft_core::world::{
    BlockPos, ChunkPos, LocalBlockPos, RegionChunkPos, RegionPos, WorldLimits,
};

const COORDINATE_CASES: [i32; 13] = [-33, -32, -17, -16, -15, -1, 0, 1, 15, 16, 31, 32, 33];

#[test]
fn chunk_local_and_section_coordinates_round_trip_at_signed_boundaries() {
    for x in COORDINATE_CASES {
        for z in COORDINATE_CASES {
            for y in [-1_i32, 0, 15, 16, 127, 128, 255, 256] {
                let block = BlockPos::new(x, y, z);
                let chunk = block.chunk();
                let local = block.local();
                assert_eq!(chunk.x, x.div_euclid(16));
                assert_eq!(chunk.z, z.div_euclid(16));
                assert_eq!(local.x(), x.rem_euclid(16) as u8);
                assert_eq!(local.y(), y.rem_euclid(16) as u8);
                assert_eq!(local.z(), z.rem_euclid(16) as u8);
                assert_eq!(chunk.block_origin().unwrap().x + i32::from(local.x()), x);
                assert_eq!(chunk.block_origin().unwrap().z + i32::from(local.z()), z);

                let section = block.section();
                let local_y = block.local_y();
                assert_eq!(section.y, y.div_euclid(16));
                assert_eq!(local_y, y.rem_euclid(16) as u8);
                let reconstructed = section
                    .block_origin()
                    .unwrap()
                    .offset_checked(
                        i32::from(local.x()),
                        i32::from(local_y),
                        i32::from(local.z()),
                    )
                    .unwrap();
                assert_eq!(reconstructed, block);
            }
        }
    }
}

#[test]
fn section_index_uses_y_then_z_then_x_order() {
    assert_eq!(LocalBlockPos::new(0, 0, 0).unwrap().section_index(), 0);
    assert_eq!(LocalBlockPos::new(1, 2, 3).unwrap().section_index(), 561);
    assert_eq!(
        LocalBlockPos::new(15, 15, 15).unwrap().section_index(),
        4095
    );
}

#[test]
fn every_local_position_maps_to_one_unique_section_index() {
    let mut visited = [false; 4096];
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let local = LocalBlockPos::new(x, y, z).unwrap();
                let index = local.section_index();
                assert!(index < visited.len());
                assert!(!visited[index]);
                visited[index] = true;
                assert_eq!(index, (y as usize * 16 + z as usize) * 16 + x as usize);
            }
        }
    }
    assert!(visited.into_iter().all(|seen| seen));
}

#[test]
fn region_mapping_uses_euclidean_division_and_reconstructs_chunks() {
    for coordinate in COORDINATE_CASES {
        let chunk = ChunkPos::new(coordinate, coordinate);
        let (region, local) = chunk.region_and_local();
        assert_eq!(region.x, coordinate.div_euclid(32));
        assert_eq!(region.z, coordinate.div_euclid(32));
        assert_eq!(local.x(), coordinate.rem_euclid(32) as u8);
        assert_eq!(local.z(), coordinate.rem_euclid(32) as u8);
        assert_eq!(ChunkPos::from_region_local(region, local).unwrap(), chunk);
        assert_eq!(
            local.region_index(),
            usize::from(local.x()) + usize::from(local.z()) * 32
        );
    }
}

#[test]
fn world_limits_distinguish_valid_y_from_out_of_bounds() {
    let limits = WorldLimits::new(0, 256).unwrap();
    for y in [0, 15, 16, 127, 128, 255] {
        assert!(limits.contains_y(y));
    }
    for y in [-1, 256] {
        assert!(!limits.contains_y(y));
    }
    assert!(WorldLimits::new(0, 0).is_err());
    assert!(WorldLimits::new(i32::MAX, 1).is_err());
    assert!(LocalBlockPos::new(16, 0, 0).is_err());
    assert!(RegionChunkPos::new(32, 0).is_err());
}

#[test]
fn coordinate_arithmetic_rejects_overflow_without_wrapping() {
    assert!(
        BlockPos::new(i32::MAX, 0, 0)
            .offset_checked(1, 0, 0)
            .is_err()
    );
    assert!(
        BlockPos::new(i32::MIN, 0, 0)
            .offset_checked(-1, 0, 0)
            .is_err()
    );
    assert!(ChunkPos::new(i32::MAX, 0).block_origin().is_err());
    assert!(
        ChunkPos::from_region_local(
            RegionPos::new(i32::MAX, 0),
            RegionChunkPos::new(31, 0).unwrap()
        )
        .is_err()
    );
}

#[test]
fn signed_integer_extrema_decompose_without_overflow() {
    for x in [i32::MIN, i32::MAX] {
        let block = BlockPos::new(x, 0, x);
        let chunk = block.chunk();
        let local = block.local();
        assert_eq!(chunk.x * 16 + i32::from(local.x()), x);
        assert_eq!(chunk.z * 16 + i32::from(local.z()), x);
        assert_eq!(chunk.block_origin().unwrap().x + i32::from(local.x()), x);
        assert_eq!(chunk.block_origin().unwrap().z + i32::from(local.z()), x);
    }
}
