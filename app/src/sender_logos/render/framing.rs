//! Fits a mark to the circle that GTK and the conversation header put over it.

use super::{LOGO_EDGE, resample_rgba};

type Pixel = [u8; 4];

// Leave about one display pixel around the artwork even in the 24 px layout.
const INK_RADIUS: f64 = 57.0;

/// Bounds in the normalized square, with exclusive right and bottom edges.
#[derive(Clone, Copy)]
struct Rect {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Rect {
    const CANVAS: Self = Self {
        left: 0,
        top: 0,
        right: LOGO_EDGE,
        bottom: LOGO_EDGE,
    };

    fn width(self) -> usize {
        self.right - self.left
    }

    fn height(self) -> usize {
        self.bottom - self.top
    }

    fn edge(self) -> impl Iterator<Item = usize> {
        (self.left..self.right)
            .flat_map(move |x| [self.top * LOGO_EDGE + x, (self.bottom - 1) * LOGO_EDGE + x])
            .chain(
                (self.top + 1..self.bottom - 1)
                    .flat_map(move |y| [y * LOGO_EDGE + self.left, y * LOGO_EDGE + self.right - 1]),
            )
    }
}

fn close(a: Pixel, b: Pixel, tolerance: u8) -> bool {
    a[..3]
        .iter()
        .zip(b)
        .all(|(x, y)| x.abs_diff(y) <= tolerance)
}

// A gradient or photograph has no single background to extend.
fn flat_backing(pixels: &[Pixel]) -> Option<Pixel> {
    let last = LOGO_EDGE - 1;
    [0, last, last * LOGO_EDGE, pixels.len() - 1]
        .map(|i| pixels[i])
        .into_iter()
        .find(|&color| {
            let matching = Rect::CANVAS
                .edge()
                .filter(|&i| close(pixels[i], color, 12))
                .count();
            matching * 5 >= (4 * last) * 4
        })
}

fn ink(pixels: &[Pixel], area: Rect, backing: Pixel) -> impl Iterator<Item = (usize, usize)> + '_ {
    (area.top..area.bottom).flat_map(move |y| {
        (area.left..area.right)
            .filter(move |&x| !close(pixels[y * LOGO_EDGE + x], backing, 24))
            .map(move |x| (x, y))
    })
}

fn bounds(points: impl Iterator<Item = (usize, usize)>) -> Option<(Rect, usize)> {
    let mut count = 0;
    let mut r = Rect {
        left: LOGO_EDGE,
        top: LOGO_EDGE,
        right: 0,
        bottom: 0,
    };
    for (x, y) in points {
        count += 1;
        r.left = r.left.min(x);
        r.top = r.top.min(y);
        r.right = r.right.max(x + 1);
        r.bottom = r.bottom.max(y + 1);
    }
    (count != 0).then_some((r, count))
}

// Some favicons already have a colored tile around the lettering. A complete
// ring of one color lets us extend that tile through the old outer margin.
fn inset_tile(pixels: &[Pixel], mark: Rect, outer: Pixel) -> Option<(Rect, Rect, Pixel)> {
    let short = mark.width().min(mark.height());
    let long = mark.width().max(mark.height());
    if short < 16 || short * 8 < long * 7 {
        return None;
    }
    for percent in [2, 4, 6, 10] {
        let d = (short * percent / 100).max(1);
        let inner = Rect {
            left: mark.left + d,
            top: mark.top + d,
            right: mark.right - d,
            bottom: mark.bottom - d,
        };
        let color = pixels[inner.top * LOGO_EDGE + inner.left];
        if close(color, outer, 32) {
            continue;
        }
        let breaks = inner
            .edge()
            .filter(|&i| !close(pixels[i], color, 16))
            .count();
        // An edge-to-edge tile sometimes has a thin export border. Its symbol
        // can cross a side, so recognize the plate from all four corners.
        let thin_border = percent == 2
            && short >= LOGO_EDGE - 8
            && [inner.top, inner.bottom - 1].into_iter().all(|y| {
                [inner.left, inner.right - 1]
                    .into_iter()
                    .all(|x| close(pixels[y * LOGO_EDGE + x], color, 16))
            })
            && breaks * 10 <= 2 * (inner.width() + inner.height() - 2);
        // A colored outline around a mostly empty center is artwork itself.
        if (breaks == 0 || thin_border)
            && let Some((strokes, count)) = bounds(ink(pixels, inner, color))
            && count >= short * long / 100
            && count * 2 < inner.width() * inner.height()
        {
            return Some((inner, strokes, color));
        }
    }
    None
}

fn radius_squared(x: usize, y: usize, cx: f64, cy: f64) -> f64 {
    (x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)
}

/// Returns true when a flat-backed logo needs a different frame. The canvas
/// is already opaque and bounded to 128 px for both new and cached logos.
pub(super) fn fit_circle(canvas: &mut [u8]) -> bool {
    let (pixels, _) = canvas.as_chunks_mut::<4>();
    let Some(outer) = flat_backing(pixels) else {
        return false;
    };
    let Some((mut mark, _)) = bounds(ink(pixels, Rect::CANVAS, outer)) else {
        return false;
    };

    let center = LOGO_EDGE as f64 / 2.0;
    let (area, backing, native_scale) =
        if let Some((inner, strokes, tile)) = inset_tile(pixels, mark, outer) {
            let scale = LOGO_EDGE as f64 / mark.width().max(mark.height()) as f64;
            mark = strokes;
            (inner, tile, scale)
        } else {
            if ink(pixels, mark, outer)
                .all(|(x, y)| radius_squared(x, y, center, center) <= INK_RADIUS.powi(2))
            {
                return false;
            }
            (Rect::CANVAS, outer, 1.0)
        };

    let cx = (mark.left + mark.right) as f64 / 2.0;
    let cy = (mark.top + mark.bottom) as f64 / 2.0;
    let radius = ink(pixels, mark, backing)
        .map(|(x, y)| radius_squared(x, y, cx, cy))
        .fold(0.0, f64::max)
        .sqrt()
        + 1.0;
    let scale = native_scale.min(INK_RADIUS / radius);

    // Retain the antialiasing just outside the visible ink.
    let crop = Rect {
        left: mark.left.saturating_sub(1).max(area.left),
        top: mark.top.saturating_sub(1).max(area.top),
        right: (mark.right + 1).min(area.right),
        bottom: (mark.bottom + 1).min(area.bottom),
    };
    let w = (crop.width() as f64 * scale)
        .round()
        .clamp(1.0, LOGO_EDGE as f64) as usize;
    let h = (crop.height() as f64 * scale)
        .round()
        .clamp(1.0, LOGO_EDGE as f64) as usize;
    let mut src = Vec::with_capacity(crop.width() * crop.height() * 4);
    for y in crop.top..crop.bottom {
        src.extend_from_slice(
            pixels[y * LOGO_EDGE + crop.left..y * LOGO_EDGE + crop.right].as_flattened(),
        );
    }
    let scaled = resample_rgba(&src, crop.width(), crop.height(), w, h);
    pixels.fill(backing);
    let x = (LOGO_EDGE - w) / 2;
    let y = (LOGO_EDGE - h) / 2;
    for (row, data) in scaled.chunks_exact(w * 4).enumerate() {
        let pos = (y + row) * LOGO_EDGE + x;
        pixels[pos..pos + w]
            .as_flattened_mut()
            .copy_from_slice(data);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: Pixel = [25, 92, 178, 255];
    const WHITE: Pixel = [255; 4];

    fn image(draw: impl Fn(usize, usize) -> Pixel) -> Vec<u8> {
        (0..LOGO_EDGE * LOGO_EDGE)
            .flat_map(|i| draw(i % LOGO_EDGE, i / LOGO_EDGE))
            .collect()
    }

    #[test]
    fn moves_corner_strokes_inside_the_circle_and_keeps_wide_artwork_wide() {
        let mut logo = image(|x, y| {
            if x > 18 && ((x + y) % 29 < 3) && (21..102).contains(&y) {
                WHITE
            } else {
                BLUE
            }
        });
        assert!(fit_circle(&mut logo));
        let pixels = logo.as_chunks::<4>().0;
        assert_eq!(pixels[0], BLUE);
        let (mark, _) = bounds(ink(pixels, Rect::CANVAS, BLUE)).unwrap();
        assert!(mark.width() > mark.height());
        assert!(
            ink(pixels, mark, BLUE)
                .all(|(x, y)| radius_squared(x, y, 64.0, 64.0) < 59.0_f64.powi(2))
        );
        assert!(!fit_circle(&mut logo));
    }

    #[test]
    fn extends_a_flat_tile_but_preserves_a_single_color_square_mark() {
        let mut tile = image(|x, y| {
            if (19..109).contains(&x)
                && (19..109).contains(&y)
                && !((38..90).contains(&x) && (52..76).contains(&y))
            {
                BLUE
            } else {
                WHITE
            }
        });
        assert!(fit_circle(&mut tile));
        let pixels = tile.as_chunks::<4>().0;
        assert_eq!(pixels[0], BLUE);
        assert_eq!(pixels[64 * 128 + 64], WHITE);
        assert!(!fit_circle(&mut tile));

        let mut solid = image(|x, y| {
            if (20..108).contains(&x) && (20..108).contains(&y) {
                BLUE
            } else {
                WHITE
            }
        });
        fit_circle(&mut solid);
        let pixels = solid.as_chunks::<4>().0;
        assert_eq!(pixels[0], WHITE);
        assert_eq!(pixels[64 * 128 + 64], BLUE);
    }

    #[test]
    fn keeps_a_hollow_frame_and_recognizes_a_thin_export_margin() {
        let mut outline = image(|x, y| {
            let inside = (19..109).contains(&x) && (19..109).contains(&y);
            let hole = (26..102).contains(&x) && (26..102).contains(&y);
            if inside && !hole { BLUE } else { WHITE }
        });
        fit_circle(&mut outline);
        assert_eq!(&outline[..4], &WHITE);
        assert_eq!(outline.as_chunks::<4>().0[64 * 128 + 64], WHITE);
        assert!(outline.as_chunks::<4>().0.contains(&BLUE));

        let mut tile = image(|x, y| {
            let inside = (2..126).contains(&x) && (2..126).contains(&y);
            let crosses_edge = x < 96 && y.abs_diff(64) < (6 * x).min(30);
            if inside && !crosses_edge {
                BLUE
            } else {
                WHITE
            }
        });
        assert!(fit_circle(&mut tile));
        assert_eq!(&tile[..4], &BLUE);
        assert!(!fit_circle(&mut tile));
    }

    #[test]
    fn keeps_well_framed_art_and_multicolor_covers_pixel_for_pixel() {
        let mark = image(|x, y| {
            if (30..98).contains(&x) && (42..86).contains(&y) {
                BLUE
            } else {
                WHITE
            }
        });
        let cover = image(|x, y| [(2 * x) as u8, (2 * y) as u8, 128, 255]);
        for original in [mark, cover] {
            let mut framed = original.clone();
            assert!(!fit_circle(&mut framed));
            assert_eq!(framed, original);
        }
    }
}
