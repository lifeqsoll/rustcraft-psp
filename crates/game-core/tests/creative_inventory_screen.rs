use rustcraft_core::gui_raster::merge_rgba8888_runs;

#[test]
fn gui_raster_rectangles_preserve_source_pixels_and_merge_vertical_runs() {
    let transparent = [0, 0, 0, 0];
    let first = [16, 32, 48, 255];
    let second = [64, 80, 96, 255];
    let third = [112, 128, 144, 192];
    let pixels = [
        first,
        first,
        transparent,
        second,
        second,
        first,
        first,
        transparent,
        second,
        second,
        first,
        third,
        transparent,
        second,
        second,
        transparent,
        transparent,
        transparent,
        transparent,
        transparent,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();

    let rectangles = merge_rgba8888_runs(5, 4, &pixels).expect("valid RGBA fixture");

    assert_eq!(rectangles.len(), 4);
    let mut reconstructed = vec![0; pixels.len()];
    for rectangle in rectangles {
        for y in rectangle.y..rectangle.y + rectangle.height {
            for x in rectangle.x..rectangle.x + rectangle.width {
                let offset = (usize::from(y) * 5 + usize::from(x)) * 4;
                reconstructed[offset..offset + 4].copy_from_slice(&rectangle.rgba);
            }
        }
    }
    assert_eq!(reconstructed, pixels);
}

#[test]
fn gui_raster_rejects_invalid_dimensions_and_pixel_lengths() {
    assert!(merge_rgba8888_runs(0, 1, &[]).is_err());
    assert!(merge_rgba8888_runs(1, 1, &[0; 3]).is_err());
}
