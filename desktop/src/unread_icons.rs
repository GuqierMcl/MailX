//! Pictures for the unread indicators that Windows does not draw itself: the
//! number laid over the taskbar button and the dot on the tray icon. Both are
//! drawn in code, so no extra artwork has to be kept in step with the logo.
//!
//! The overlay is 32×32 RGBA, which Windows shrinks to the small icon size;
//! its digits are drawn on 2-pixel cells and centred by their ink. The tray
//! icon is drawn at the size the notification area really uses, scaled down
//! here from a large source.

/// Edge length of the overlay.
pub(crate) const SIZE: u32 = 32;

const OVERLAY_RED: [u8; 3] = [0xD9, 0x30, 0x25];
const TRAY_BLUE: [u8; 3] = [0x25, 0x63, 0xEB];
const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// 5×7 glyphs for the overlay, one row per byte, high bit on the left.
const GLYPH_WIDTH: usize = 5;
const GLYPH_HEIGHT: usize = 7;
const SCALE: usize = 2;
const GAP: usize = 2;

fn glyph(c: char) -> Option<[u8; GLYPH_HEIGHT]> {
    Some(match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        _ => return None,
    })
}

/// The text on the overlay: the count up to 9, then "9+". There is room for
/// two glyphs at most, and past nine the exact number matters less than
/// knowing there is a lot.
pub(crate) fn overlay_label(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=9 => Some(count.to_string()),
        _ => Some("9+".to_owned()),
    }
}

/// A red disc with the unread count in white, for the taskbar overlay.
/// `None` for zero, which clears the overlay.
pub(crate) fn overlay(count: u32) -> Option<Vec<u8>> {
    let label = overlay_label(count)?;
    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    let centre = SIZE as f32 / 2.0;
    paint_disc(
        &mut pixels,
        SIZE as usize,
        centre,
        centre,
        centre,
        OVERLAY_RED,
    );
    // Every lit cell of the label, in glyph cells, then centred on the disc
    // by the cells actually lit: a glyph's box has empty columns ("1" uses
    // three of its five), and centring the box would push the ink aside.
    let mut cells = Vec::new();
    let mut origin = 0;
    for rows in label.chars().filter_map(glyph) {
        for (row, bits) in rows.iter().enumerate() {
            for column in 0..GLYPH_WIDTH {
                if bits & (0x10 >> column) != 0 {
                    cells.push((origin + column * SCALE, row * SCALE));
                }
            }
        }
        origin += GLYPH_WIDTH * SCALE + GAP;
    }
    let left = cells.iter().map(|&(x, _)| x).min()?;
    let right = cells.iter().map(|&(x, _)| x).max()? + SCALE;
    let top = cells.iter().map(|&(_, y)| y).min()?;
    let bottom = cells.iter().map(|&(_, y)| y).max()? + SCALE;
    let size = SIZE as usize;
    let x0 = (size - (right - left)) / 2;
    let y0 = (size - (bottom - top)) / 2;
    for (x, y) in cells {
        for dy in 0..SCALE {
            for dx in 0..SCALE {
                blend(
                    &mut pixels,
                    size,
                    x0 + x - left + dx,
                    y0 + y - top + dy,
                    WHITE,
                    1.0,
                );
            }
        }
    }
    Some(pixels)
}

/// Shrinks a square RGBA picture to `size`×`size` by averaging every source
/// pixel that falls in each target pixel, weighted by alpha so transparent
/// edges do not darken. Thin strokes blend in instead of being skipped,
/// which is what goes wrong when Windows shrinks a larger icon itself.
pub(crate) fn downscale(source: &[u8], source_size: usize, size: usize) -> Vec<u8> {
    let mut pixels = vec![0u8; size * size * 4];
    let ratio = source_size as f64 / size as f64;
    for y in 0..size {
        let (y0, y1) = (y as f64 * ratio, (y + 1) as f64 * ratio);
        for x in 0..size {
            let (x0, x1) = (x as f64 * ratio, (x + 1) as f64 * ratio);
            let mut sum = [0f64; 4];
            let mut area = 0f64;
            for sy in y0.floor() as usize..(y1.ceil() as usize).min(source_size) {
                let wy = (y1.min(sy as f64 + 1.0) - y0.max(sy as f64)).max(0.0);
                for sx in x0.floor() as usize..(x1.ceil() as usize).min(source_size) {
                    let wx = (x1.min(sx as f64 + 1.0) - x0.max(sx as f64)).max(0.0);
                    let weight = wx * wy;
                    let at = (sy * source_size + sx) * 4;
                    let alpha = f64::from(source[at + 3]) / 255.0;
                    for channel in 0..3 {
                        sum[channel] += f64::from(source[at + channel]) * alpha * weight;
                    }
                    sum[3] += alpha * weight;
                    area += weight;
                }
            }
            if area > 0.0 && sum[3] > 0.0 {
                let at = (y * size + x) * 4;
                for channel in 0..3 {
                    pixels[at + channel] = (sum[channel] / sum[3]).round().clamp(0.0, 255.0) as u8;
                }
                pixels[at + 3] = (sum[3] / area * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    pixels
}

/// `base` (a `size`×`size` RGBA tray icon) with a blue dot tucked into the
/// top-right corner, where the tile's rounded corner already leaves room.
/// A one-pixel transparent edge keeps it apart from the logo on light and
/// dark taskbars alike without eating into the letters.
pub(crate) fn with_dot(base: &[u8], size: usize) -> Vec<u8> {
    let mut pixels = base.to_vec();
    let unit = size as f32;
    let radius = (unit * 0.19).max(2.5);
    let (cx, cy) = (unit - radius, radius);
    cut_disc(&mut pixels, size, cx, cy, radius + (unit / 16.0).max(1.0));
    paint_disc(&mut pixels, size, cx, cy, radius, TRAY_BLUE);
    pixels
}

/// An invisible picture: the "off" frame of a flashing tray icon.
///
/// Not entirely transparent: when every alpha value of an icon is zero,
/// Windows decides it has no alpha channel and draws it through the icon
/// mask instead, which shows as black blocks. One corner pixel at the lowest
/// opacity keeps the alpha channel in use and cannot be seen.
pub(crate) fn blank(size: usize) -> Vec<u8> {
    let mut pixels = vec![0u8; size * size * 4];
    if let Some(alpha) = pixels.get_mut(3) {
        *alpha = 1;
    }
    pixels
}

/// How much of pixel (x, y) lies inside the circle, from a 4×4 sample grid.
fn coverage(x: usize, y: usize, cx: f32, cy: f32, radius: f32) -> f32 {
    const STEPS: usize = 4;
    let mut inside = 0;
    for sy in 0..STEPS {
        for sx in 0..STEPS {
            let px = x as f32 + (sx as f32 + 0.5) / STEPS as f32 - cx;
            let py = y as f32 + (sy as f32 + 0.5) / STEPS as f32 - cy;
            if px * px + py * py <= radius * radius {
                inside += 1;
            }
        }
    }
    inside as f32 / (STEPS * STEPS) as f32
}

fn paint_disc(pixels: &mut [u8], size: usize, cx: f32, cy: f32, radius: f32, color: [u8; 3]) {
    for y in 0..size {
        for x in 0..size {
            let amount = coverage(x, y, cx, cy, radius);
            if amount > 0.0 {
                blend(pixels, size, x, y, color, amount);
            }
        }
    }
}

/// Makes the circle transparent, softly at its edge.
fn cut_disc(pixels: &mut [u8], size: usize, cx: f32, cy: f32, radius: f32) {
    for y in 0..size {
        for x in 0..size {
            let amount = coverage(x, y, cx, cy, radius);
            if amount > 0.0 {
                let alpha = &mut pixels[(y * size + x) * 4 + 3];
                *alpha = (f32::from(*alpha) * (1.0 - amount)).round() as u8;
            }
        }
    }
}

/// Paints `color` at `amount` opacity over the straight-alpha pixel.
fn blend(pixels: &mut [u8], size: usize, x: usize, y: usize, color: [u8; 3], amount: f32) {
    let at = (y * size + x) * 4;
    let pixel = &mut pixels[at..at + 4];
    let below = f32::from(pixel[3]) / 255.0;
    let alpha = amount + below * (1.0 - amount);
    if alpha <= 0.0 {
        return;
    }
    for channel in 0..3 {
        let mixed = (f32::from(color[channel]) * amount
            + f32::from(pixel[channel]) * below * (1.0 - amount))
            / alpha;
        pixel[channel] = mixed.round() as u8;
    }
    pixel[3] = (alpha * 255.0).round() as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_size(pixels: &[u8], size: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * size + x) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    }

    fn at(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
        at_size(pixels, SIZE as usize, x, y)
    }

    #[test]
    fn the_label_counts_to_nine_then_says_more() {
        assert_eq!(overlay_label(0), None);
        assert_eq!(overlay_label(1).as_deref(), Some("1"));
        assert_eq!(overlay_label(9).as_deref(), Some("9"));
        assert_eq!(overlay_label(10).as_deref(), Some("9+"));
        assert_eq!(overlay_label(u32::MAX).as_deref(), Some("9+"));
        assert!(overlay(0).is_none());
    }

    #[test]
    fn the_overlay_is_a_red_disc_with_white_text_and_clear_corners() {
        for count in [1, 7, 42] {
            let pixels = overlay(count).unwrap();
            assert_eq!(pixels.len(), (SIZE * SIZE * 4) as usize);
            assert_eq!(at(&pixels, 0, 0)[3], 0);
            assert_eq!(at(&pixels, 31, 31)[3], 0);
            // Just inside the edge, away from any glyph.
            assert_eq!(at(&pixels, 16, 1), [0xD9, 0x30, 0x25, 255]);
            assert!(
                pixels.chunks(4).any(|p| p == [255, 255, 255, 255]),
                "count {count} has no text"
            );
        }
    }

    #[test]
    fn the_text_is_centred_on_the_disc() {
        for count in 1..=10 {
            let pixels = overlay(count).unwrap();
            let white: Vec<(usize, usize)> = (0..SIZE as usize)
                .flat_map(|y| (0..SIZE as usize).map(move |x| (x, y)))
                .filter(|&(x, y)| at(&pixels, x, y) == [255, 255, 255, 255])
                .collect();
            let (left, right) = (
                white.iter().map(|p| p.0).min().unwrap(),
                white.iter().map(|p| p.0).max().unwrap(),
            );
            let (top, bottom) = (
                white.iter().map(|p| p.1).min().unwrap(),
                white.iter().map(|p| p.1).max().unwrap(),
            );
            // The space on either side differs by no more than a pixel.
            let size = SIZE as usize - 1;
            assert!(
                left.abs_diff(size - right) <= 1,
                "count {count}: {left}..{right}"
            );
            assert!(
                top.abs_diff(size - bottom) <= 1,
                "count {count}: {top}..{bottom}"
            );
        }
    }

    #[test]
    fn every_label_glyph_exists_and_fits_on_the_disc() {
        for c in "0123456789+".chars() {
            assert!(glyph(c).is_some());
        }
        // "9+" is the widest label: it must stay well inside the circle.
        let width = 2 * GLYPH_WIDTH * SCALE + GAP;
        assert!(width + 8 <= SIZE as usize);
    }

    #[test]
    fn the_dot_sits_in_the_corner_and_leaves_the_middle_alone() {
        for size in [16usize, 20, 24, 32, 48] {
            let base: Vec<u8> = [10u8, 20, 30, 255].repeat(size * size);
            let dotted = with_dot(&base, size);
            let radius = (size as f32 * 0.19).max(2.5) as usize;
            assert_eq!(
                at_size(&dotted, size, size - radius, radius),
                [0x25, 0x63, 0xEB, 255],
                "size {size}"
            );
            assert_eq!(at_size(&dotted, size, 1, size - 2), [10, 20, 30, 255]);
            assert_eq!(
                at_size(&dotted, size, size / 2, size / 2),
                [10, 20, 30, 255],
                "size {size}: the middle of the logo is covered"
            );
            let blank = blank(size);
            assert_eq!(blank.len(), size * size * 4);
            // Invisible, yet not all-zero alpha (see `blank`).
            assert!(blank.chunks(4).all(|p| p[3] <= 1));
            assert!(blank.chunks(4).any(|p| p[3] > 0));
        }
    }

    #[test]
    fn downscaling_averages_and_keeps_transparency() {
        // 4×4: left half opaque white, right half transparent.
        let row: Vec<u8> = [
            [255u8, 255, 255, 255],
            [255, 255, 255, 255],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
        ]
        .concat();
        let source = row.repeat(4);
        let half = downscale(&source, 4, 2);
        assert_eq!(at_size(&half, 2, 0, 0), [255, 255, 255, 255]);
        assert_eq!(at_size(&half, 2, 1, 1)[3], 0);
        // An uneven ratio blends the shared column instead of dropping it,
        // and the transparent part does not darken the colour.
        let third = downscale(&source, 4, 3);
        let middle = at_size(&third, 3, 1, 1);
        assert_eq!(&middle[..3], &[255, 255, 255]);
        assert!(middle[3] > 0 && middle[3] < 255);
    }
}
