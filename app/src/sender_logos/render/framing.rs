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

/// An app icon with nothing but a plain margin around it: a filled square
/// whose corners are rounded or not.
struct Tile {
    mark: Rect,
    /// The radii of the corners: top left, top right, bottom left, bottom
    /// right.
    radii: [f64; 4],
}

impl Tile {
    /// How far the edge may stray from the shape, in pixels, since every
    /// maker of icons rounds the corners a little differently.
    const SLACK: f64 = 2.5;

    /// The tile that fills `mark`. A disc is none, since a round mark sits
    /// well in a circle, and neither is a square with a gap in its sides, a
    /// frame around nothing or a square of one color.
    fn of(pixels: &[Pixel], mark: Rect, outer: Pixel) -> Option<Self> {
        let (w, h) = (mark.width(), mark.height());
        let short = w.min(h);
        if short < 16 || short * 8 < w.max(h) * 7 {
            return None;
        }
        let at = |x: usize, y: usize| pixels[(mark.top + y) * LOGO_EDGE + mark.left + x];
        let bare = |x: usize, y: usize| close(at(x, y), outer, 24);
        let radii =
            [(false, false), (true, false), (false, true), (true, true)].map(|(right, bottom)| {
                let bared: usize = (0..h / 2)
                    .map(|y| {
                        let y = if bottom { h - 1 - y } else { y };
                        (0..w / 2)
                            .take_while(|&x| bare(if right { w - 1 - x } else { x }, y))
                            .count()
                    })
                    .sum();
                // What an arc of radius r leaves of its corner is r²(1 - π/4).
                (bared as f64 / 0.2146).sqrt()
            });
        if radii.iter().any(|&r| r > short as f64 * 0.36) {
            return None;
        }
        let tile = Self { mark, radii };
        let holds = |x: usize, y: usize| tile.holds(mark.left + x, mark.top + y, Self::SLACK);
        let closed = |line: &mut dyn Iterator<Item = (usize, usize)>| {
            line.take_while(|&(x, y)| bare(x, y))
                .all(|(x, y)| !holds(x, y))
        };
        let whole = (0..h).all(|y| {
            let row = (0..w).map(|x| (x, y));
            closed(&mut row.clone()) && closed(&mut row.rev())
        }) && (0..w).all(|x| {
            let column = (0..h).map(|y| (x, y));
            closed(&mut column.clone()) && closed(&mut column.rev())
        }) && ink(pixels, mark, outer).all(|(x, y)| tile.holds(x, y, -Self::SLACK));

        let other_than = |color: Pixel| {
            (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .filter(|&(x, y)| holds(x, y) && !close(at(x, y), color, 24))
                .count()
        };
        let drawn = other_than(outer) * 2 > w * h && other_than(at(w / 2, h / 2)) * 100 >= w * h;
        (whole && drawn).then_some(tile)
    }

    /// How far the middle of a pixel of `mark` is from the two sides of the
    /// corner nearest to it, and the radius of that corner.
    fn corner(&self, x: usize, y: usize) -> (f64, f64, f64) {
        let mark = self.mark;
        let (to_left, to_right) = (x - mark.left, mark.right - 1 - x);
        let (to_top, to_bottom) = (y - mark.top, mark.bottom - 1 - y);
        let nearest = usize::from(to_right < to_left) + 2 * usize::from(to_bottom < to_top);
        (
            to_left.min(to_right) as f64 + 0.5,
            to_top.min(to_bottom) as f64 + 0.5,
            self.radii[nearest],
        )
    }

    /// Whether a pixel of `mark` is on the tile, `margin` or more from its
    /// edge.
    fn holds(&self, x: usize, y: usize, margin: f64) -> bool {
        let (dx, dy, r) = self.corner(x, y);
        if dx < r && dy < r {
            (r - dx).hypot(r - dy) <= r - margin
        } else {
            dx.min(dy) >= margin
        }
    }

    /// The color all along the edge of a plain tile, and how far in it
    /// starts, since a small icon made larger blends into its margin.
    fn plain(&self, pixels: &[Pixel], outer: Pixel) -> Option<(f64, Pixel)> {
        let mark = self.mark;
        let short = mark.width().min(mark.height());
        [2, 4, 6, 10].into_iter().find_map(|percent| {
            let depth = (short * percent / 100).max(1) as f64;
            let mut ring = (mark.top..mark.bottom)
                .flat_map(|y| (mark.left..mark.right).map(move |x| (x, y)))
                .filter(|&(x, y)| self.holds(x, y, depth) && !self.holds(x, y, depth + 1.0))
                .map(|(x, y)| pixels[y * LOGO_EDGE + x]);
            let color = ring.next()?;
            let plain = !close(color, outer, 32) && ring.all(|other| close(other, color, 16));
            plain.then_some((depth, color))
        })
    }

    /// The nearest pixel of `mark` that is on the tile, clear of its edge.
    fn nearest(&self, x: usize, y: usize) -> (usize, usize) {
        const CLEAR: f64 = 1.5;
        let (mut dx, mut dy, r) = self.corner(x, y);
        let from_arc = (r - dx).hypot(r - dy);
        if r > CLEAR && dx < r && dy < r && from_arc > r - CLEAR {
            let pull = (r - CLEAR) / from_arc;
            (dx, dy) = (r - (r - dx) * pull, r - (r - dy) * pull);
        }
        let from_side = |at: usize, low: usize, high: usize, by: f64| {
            let by = by.max(CLEAR) as usize;
            if at - low <= high - 1 - at {
                low + by
            } else {
                high - 1 - by
            }
        };
        let mark = self.mark;
        (
            from_side(x, mark.left, mark.right, dx),
            from_side(y, mark.top, mark.bottom, dy),
        )
    }

    /// The tile as large as the whole canvas, its corners filled up.
    fn spread(&self, pixels: &[Pixel], outer: Pixel) -> Vec<u8> {
        let mark = self.mark;
        let side = mark.width().min(mark.height());
        let left = mark.left + (mark.width() - side) / 2;
        let top = mark.top + (mark.height() - side) / 2;
        let plain = self.plain(pixels, outer);
        let mut square = Vec::with_capacity(side * side * 4);
        for y in top..top + side {
            for x in left..left + side {
                let color = match plain {
                    Some((depth, color)) if !self.holds(x, y, depth) => color,
                    Some(_) => pixels[y * LOGO_EDGE + x],
                    None => {
                        let (x, y) = self.nearest(x, y);
                        pixels[y * LOGO_EDGE + x]
                    }
                };
                square.extend_from_slice(&color);
            }
        }
        resample_rgba(&square, side, side, LOGO_EDGE, LOGO_EDGE)
    }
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
        } else if let Some(tile) = Tile::of(pixels, mark, outer) {
            let spread = tile.spread(pixels, outer);
            canvas.copy_from_slice(&spread);
            // What is drawn on it may reach into the corners.
            fit_circle(canvas);
            return true;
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

    /// Whether a pixel is in a square of 88 pixels in the middle of the
    /// canvas with corners of `radius`, less `margin` all around.
    fn in_icon(x: usize, y: usize, radius: f64, margin: f64) -> bool {
        let (dx, dy) = (x as f64 + 0.5 - 64.0, y as f64 + 0.5 - 64.0);
        let beyond = |d: f64| (d.abs() - (44.0 - radius)).max(0.0);
        beyond(dx).hypot(beyond(dy)) <= radius - margin && dx.abs().max(dy.abs()) <= 44.0 - margin
    }

    #[test]
    fn an_app_icon_with_rounded_corners_fills_the_circle() {
        // Its lettering ends close to the right side, as that of many does.
        let lettering = |x: usize, y: usize| {
            (32..76).contains(&x) && (40..88).contains(&y)
                || (76..106).contains(&x) && (52..58).contains(&y)
        };
        for radius in [0.0, 6.0, 19.0, 30.0] {
            let mut icon = image(|x, y| match in_icon(x, y, radius, 0.0) {
                true if lettering(x, y) => WHITE,
                true => BLUE,
                false => WHITE,
            });
            assert!(fit_circle(&mut icon), "radius {radius}");
            let pixels = icon.as_chunks::<4>().0;
            assert!(
                Rect::CANVAS.edge().all(|i| close(pixels[i], BLUE, 2)),
                "radius {radius}"
            );
            let drawn: Vec<_> = ink(pixels, Rect::CANVAS, BLUE).collect();
            // A quarter of the icon was lettering, and the circle is larger.
            assert!(drawn.len() > 2_300, "radius {radius}: {}", drawn.len());
            assert!(
                drawn
                    .iter()
                    .all(|&(x, y)| radius_squared(x, y, 64.0, 64.0) < 59.0_f64.powi(2)),
                "radius {radius}"
            );
            assert!(!fit_circle(&mut icon), "radius {radius}");
        }
    }

    #[test]
    fn an_icon_in_many_colors_fills_the_circle_too() {
        let mut icon = image(|x, y| match in_icon(x, y, 20.0, 0.0) {
            true => [x as u8, 40, 2 * y as u8, 255],
            false => WHITE,
        });
        assert!(fit_circle(&mut icon));
        let pixels = icon.as_chunks::<4>().0;
        // None of the old margin is left, and no color but the icon's own.
        assert!(pixels.iter().all(|pixel| pixel[1] == 40));
        assert!(pixels[64 * 128][0] < 30 && pixels[64 * 128 + 127][0] > 98);
        assert!(!fit_circle(&mut icon));
    }

    #[test]
    fn art_that_only_looks_like_an_icon_keeps_its_margin() {
        let dot = |x: usize, y: usize| (56..72).contains(&x) && (56..72).contains(&y);
        // A disc, a square of one color, a frame, four squares and a stop
        // sign.
        let disc = image(|x, y| match in_icon(x, y, 44.0, 0.0) {
            true if !dot(x, y) => BLUE,
            _ => WHITE,
        });
        let plain = image(|x, y| {
            if in_icon(x, y, 12.0, 0.0) {
                BLUE
            } else {
                WHITE
            }
        });
        let frame = image(
            |x, y| match in_icon(x, y, 12.0, 0.0) && !in_icon(x, y, 12.0, 6.0) {
                true => BLUE,
                false => WHITE,
            },
        );
        let four = image(
            |x, y| match (x.abs_diff(64) < 3 || y.abs_diff(64) < 3, y < 64) {
                (false, true) if in_icon(x, y, 1.0, 0.0) => BLUE,
                (false, false) if in_icon(x, y, 1.0, 0.0) => [200, 60, 20, 255],
                _ => WHITE,
            },
        );
        let sign = image(|x, y| {
            let (dx, dy) = (x.abs_diff(64), y.abs_diff(64));
            match dx.max(dy) < 44 && dx + dy < 62 && !dot(x, y) {
                true => BLUE,
                false => WHITE,
            }
        });
        for (name, mut art) in [
            ("disc", disc),
            ("plain", plain),
            ("frame", frame),
            ("four", four),
            ("sign", sign),
        ] {
            fit_circle(&mut art);
            assert_eq!(art.as_chunks::<4>().0[2], WHITE, "{name}");
        }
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
