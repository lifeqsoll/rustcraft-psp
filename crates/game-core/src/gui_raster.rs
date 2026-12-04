//! Exact screen-space rectangles for tiny pixel-art GUI assets.

use alloc::vec::Vec;

/// A source-pixel rectangle with the original RGBA color.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RgbaRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba: [u8; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuiRasterError {
    InvalidDimensions,
    PixelLengthMismatch,
    AllocationFailed,
}

#[derive(Clone, Copy)]
struct ActiveRun {
    x: u16,
    width: u16,
    rgba: [u8; 4],
    rectangle: usize,
}

/// Converts RGBA8888 pixels to non-overlapping, flat-color rectangles.
///
/// Adjacent equal pixels on a row are merged, then matching runs are extended
/// vertically. Fully transparent pixels are omitted. Every output pixel keeps
/// its exact source color, including partial alpha.
pub fn merge_rgba8888_runs(
    width: u16,
    height: u16,
    pixels: &[u8],
) -> Result<Vec<RgbaRect>, GuiRasterError> {
    if width == 0 || height == 0 {
        return Err(GuiRasterError::InvalidDimensions);
    }
    let pixel_count = usize::from(width)
        .checked_mul(usize::from(height))
        .ok_or(GuiRasterError::InvalidDimensions)?;
    let expected_bytes = pixel_count
        .checked_mul(4)
        .ok_or(GuiRasterError::InvalidDimensions)?;
    if pixels.len() != expected_bytes {
        return Err(GuiRasterError::PixelLengthMismatch);
    }

    let mut rectangles: Vec<RgbaRect> = Vec::new();
    let mut active: Vec<ActiveRun> = Vec::new();
    let mut next_active: Vec<ActiveRun> = Vec::new();
    active
        .try_reserve_exact(usize::from(width))
        .map_err(|_| GuiRasterError::AllocationFailed)?;
    next_active
        .try_reserve_exact(usize::from(width))
        .map_err(|_| GuiRasterError::AllocationFailed)?;

    for y in 0..height {
        next_active.clear();
        let mut x = 0_u16;
        while x < width {
            let color = pixel(pixels, width, x, y);
            if color[3] == 0 {
                x += 1;
                continue;
            }

            let run_start = x;
            x += 1;
            while x < width && pixel(pixels, width, x, y) == color {
                x += 1;
            }
            let run_width = x - run_start;
            if let Some(previous) = active.iter().find(|run: &&ActiveRun| {
                run.x == run_start && run.width == run_width && run.rgba == color
            }) {
                let previous = *previous;
                let rectangle = &mut rectangles[previous.rectangle];
                rectangle.height += 1;
                next_active.push(previous);
            } else {
                rectangles
                    .try_reserve(1)
                    .map_err(|_| GuiRasterError::AllocationFailed)?;
                let rectangle = rectangles.len();
                rectangles.push(RgbaRect {
                    x: run_start,
                    y,
                    width: run_width,
                    height: 1,
                    rgba: color,
                });
                next_active.push(ActiveRun {
                    x: run_start,
                    width: run_width,
                    rgba: color,
                    rectangle,
                });
            }
        }
        core::mem::swap(&mut active, &mut next_active);
    }

    Ok(rectangles)
}

fn pixel(pixels: &[u8], width: u16, x: u16, y: u16) -> [u8; 4] {
    let offset = (usize::from(y) * usize::from(width) + usize::from(x)) * 4;
    [
        pixels[offset],
        pixels[offset + 1],
        pixels[offset + 2],
        pixels[offset + 3],
    ]
}
