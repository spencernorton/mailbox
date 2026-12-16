//! Decodes fetched company icons off the GTK thread and normalizes them into
//! crisp 128 x 128 circular-avatar PNGs that stay legible in light and dark mode.

mod framing;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::ui::texture;

/// Output square edge in pixels: sharp at 3x scale for 24 px, 34 px, and 40 px
/// avatars and clean in the 96 px contact card.
pub(crate) const LOGO_EDGE: usize = 128;

/// Inner box used when centering transparent or non-square marks on an adaptive
/// circular backing (`128 / sqrt(2) ≈ 90.5`, keeping corners inside the circle).
const SAFE_EDGE: usize = 90;

/// Smallest acceptable raster icon edge (blocks 1 x 1 tracking pixels and stubs).
pub(crate) const MIN_EDGE: u32 = 16;

/// Largest acceptable declared pixel edge before decoding.
const MAX_EDGE: u32 = 4096;

/// Reject wide horizontal banners (`width / height > 3` or vice versa).
const MAX_ASPECT_RATIO: u32 = 3;

/// Maximum SVG document size handed to the sandboxed SVG rasterizer.
const MAX_SVG_BYTES: usize = 128 * 1024;

/// Maximum `<` XML tags allowed in an untrusted SVG before rejecting it.
const MAX_SVG_TAGS: usize = 2_500;

/// Normalized company logo ready to cache on disk as a PNG.
#[derive(Debug, Clone)]
pub(crate) struct NormalizedLogo {
    pub png: Vec<u8>,
    /// Native shorter edge before scaling (128 for vectors).
    pub native_edge: u32,
}

/// Whether `bytes` look like an SVG image rather than HTML or binary raster.
pub(crate) fn looks_like_svg(bytes: &[u8], content_type: &str) -> bool {
    let head = std::str::from_utf8(&bytes[..bytes.len().min(2048)]).unwrap_or("");
    let trimmed = head.trim_start_matches('\u{feff}').trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        return false;
    }
    if content_type
        .to_ascii_lowercase()
        .contains("image/svg+xml")
    {
        return lower.contains("<svg");
    }
    (lower.starts_with("<svg") || lower.starts_with("<?xml")) && lower.contains("<svg")
}

/// Decodes and normalizes raw fetched image bytes into a 128 x 128 PNG.
/// Must run off the GTK main thread (non-PNG/JPEG formats use glycin/gdk-pixbuf).
pub(crate) fn normalize_to_png(
    bytes: &[u8],
    content_type: &str,
    cancellable: Option<&gio::Cancellable>,
) -> Option<NormalizedLogo> {
    if bytes.len() < 40 {
        return None;
    }
    let (rgba, width, height, native_edge) = decode_rgba(bytes, content_type, cancellable)?;
    let mut canvas = compose_avatar_rgba(&rgba, width, height)?;
    framing::fit_circle(&mut canvas);
    Some(NormalizedLogo {
        png: encode_canvas(canvas),
        native_edge,
    })
}

/// Returns replacement bytes only when an existing normalized logo needs them.
pub(super) fn reframe_cached_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if texture::declared_size(bytes)? != (LOGO_EDGE as u32, LOGO_EDGE as u32) {
        return None;
    }
    let (mut canvas, _, _, _) = decode_rgba(bytes, "image/png", None)?;
    framing::fit_circle(&mut canvas).then(|| encode_canvas(canvas))
}

fn encode_canvas(canvas: Vec<u8>) -> Vec<u8> {
    let texture = gdk::MemoryTexture::new(
        LOGO_EDGE as i32,
        LOGO_EDGE as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(canvas),
        LOGO_EDGE * 4,
    );
    texture.save_to_png_bytes().to_vec()
}

fn valid_dimensions(width: u32, height: u32) -> bool {
    if width < MIN_EDGE || height < MIN_EDGE || width > MAX_EDGE || height > MAX_EDGE {
        return false;
    }
    let max_side = width.max(height);
    let min_side = width.min(height);
    max_side <= min_side.saturating_mul(MAX_ASPECT_RATIO)
}

/// Rejects overly large or dangerous SVG inputs (XXE entities, external/embedded
/// raster references, or excessive XML node counts) before invoking librsvg/glycin.
pub(crate) fn is_safe_svg(bytes: &[u8]) -> bool {
    if bytes.len() > MAX_SVG_BYTES {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    if lower.contains("<!entity")
        || lower.contains("<image")
        || lower.contains("href=\"http")
        || lower.contains("href='http")
    {
        return false;
    }
    bytes.iter().filter(|&&b| b == b'<').count() <= MAX_SVG_TAGS
}

/// Validates declared raster dimensions from container headers BEFORE decoding
/// so decompression bombs (GIF, BMP, WebP, ICO, PNG, JPEG, TIFF) are rejected
/// before any full pixel buffer is allocated.
pub(crate) fn declared_raster_bounds_ok(bytes: &[u8]) -> bool {
    if let Some((w, h)) = texture::declared_size(bytes) {
        return valid_dimensions(w, h) && crate::photos::fits(bytes);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let Some(w) = bytes.get(6..8).and_then(|s| Some(u16::from_le_bytes(s.try_into().ok()?)))
        else {
            return false;
        };
        let Some(h) = bytes.get(8..10).and_then(|s| Some(u16::from_le_bytes(s.try_into().ok()?)))
        else {
            return false;
        };
        return valid_dimensions(u32::from(w), u32::from(h));
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        let Some(w) = bytes
            .get(18..22)
            .and_then(|s| Some(i32::from_le_bytes(s.try_into().ok()?).unsigned_abs()))
        else {
            return false;
        };
        let Some(h) = bytes
            .get(22..26)
            .and_then(|s| Some(i32::from_le_bytes(s.try_into().ok()?).unsigned_abs()))
        else {
            return false;
        };
        return valid_dimensions(w, h);
    }
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let dims = match &bytes[12..16] {
            b"VP8 " => {
                let w = u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff;
                let h = u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff;
                Some((u32::from(w), u32::from(h)))
            }
            b"VP8L" if bytes[20] == 0x2f => {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let w = (bits & 0x3fff) + 1;
                let h = ((bits >> 14) & 0x3fff) + 1;
                Some((w, h))
            }
            b"VP8X" => {
                let w = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]) + 1;
                let h = u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]) + 1;
                Some((w, h))
            }
            _ => None,
        };
        return dims.is_some_and(|(w, h)| valid_dimensions(w, h));
    }
    // ICO container: `[0, 0, 1, 0]` + u16 count + 16-byte ICONDIRENTRY table.
    if bytes.len() >= 22 && bytes[0..4] == [0, 0, 1, 0] {
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        if count == 0 || count > 32 || bytes.len() < 6 + count * 16 {
            return false;
        }
        let mut any_valid = false;
        for i in 0..count {
            let entry = &bytes[6 + i * 16..6 + (i + 1) * 16];
            let mut w = if entry[0] == 0 { 256u32 } else { u32::from(entry[0]) };
            let mut h = if entry[1] == 0 { 256u32 } else { u32::from(entry[1]) };
            let img_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            let img_off = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
            if let Some(end) = img_off.checked_add(img_size)
                && let Some(slice) = bytes.get(img_off..end)
                && let Some((pw, ph)) = texture::declared_size(slice)
            {
                w = pw;
                h = ph;
            }
            if w > MAX_EDGE || h > MAX_EDGE {
                return false;
            }
            if valid_dimensions(w, h) {
                any_valid = true;
            }
        }
        return any_valid;
    }
    false
}

fn decode_rgba(
    bytes: &[u8],
    content_type: &str,
    cancellable: Option<&gio::Cancellable>,
) -> Option<(Vec<u8>, usize, usize, u32)> {
    if looks_like_svg(bytes, content_type) {
        if !is_safe_svg(bytes) {
            return None;
        }
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_stream_at_scale(
            &stream,
            LOGO_EDGE as i32,
            LOGO_EDGE as i32,
            true,
            cancellable,
        )
        .ok()?;
        let (w, h) = (
            u32::try_from(pixbuf.width()).ok()?,
            u32::try_from(pixbuf.height()).ok()?,
        );
        if !valid_dimensions(w, h) {
            return None;
        }
        let rgba = pixbuf_to_rgba(&pixbuf)?;
        return Some((rgba, w as usize, h as usize, LOGO_EDGE as u32));
    }

    // Reject obvious HTML responses disguised as an icon URL.
    let prefix = std::str::from_utf8(&bytes[..bytes.len().min(256)])
        .unwrap_or("")
        .trim_start()
        .to_ascii_lowercase();
    if prefix.starts_with("<!doctype") || prefix.starts_with("<html") {
        return None;
    }

    // Reject unknown containers or oversized/extreme-aspect images BEFORE any
    // decoder allocates pixel memory.
    if !declared_raster_bounds_ok(bytes) {
        return None;
    }

    if texture::decoded_in_process(bytes) {
        let tex = gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok()?;
        let (w, h) = (
            u32::try_from(tex.width()).ok()?,
            u32::try_from(tex.height()).ok()?,
        );
        if !valid_dimensions(w, h) {
            return None;
        }
        let mut downloader = gdk::TextureDownloader::new(&tex);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (raw, stride) = downloader.download_bytes();
        let rgba = pack_rgba(&raw, w as usize, h as usize, stride);
        return Some((rgba, w as usize, h as usize, w.min(h)));
    }

    // ICO, WebP, GIF, BMP: gdk-pixbuf delegates to glycin's sandboxed loader
    // on GNOME 49+ and selects the largest ICO frame automatically.
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, cancellable).ok()?;
    let (w, h) = (
        u32::try_from(pixbuf.width()).ok()?,
        u32::try_from(pixbuf.height()).ok()?,
    );
    if !valid_dimensions(w, h) {
        return None;
    }
    let rgba = pixbuf_to_rgba(&pixbuf)?;
    Some((rgba, w as usize, h as usize, w.min(h)))
}

fn pack_rgba(raw: &[u8], width: usize, height: usize, stride: usize) -> Vec<u8> {
    let row_bytes = width * 4;
    let mut out = Vec::with_capacity(row_bytes * height);
    for y in 0..height {
        let start = y * stride;
        out.extend_from_slice(&raw[start..start + row_bytes]);
    }
    out
}

fn pixbuf_to_rgba(pixbuf: &gtk::gdk_pixbuf::Pixbuf) -> Option<Vec<u8>> {
    let width = usize::try_from(pixbuf.width()).ok()?;
    let height = usize::try_from(pixbuf.height()).ok()?;
    let channels = usize::try_from(pixbuf.n_channels()).ok()?;
    let stride = usize::try_from(pixbuf.rowstride()).ok()?;
    if pixbuf.bits_per_sample() != 8 || !matches!(channels, 3 | 4) {
        return None;
    }
    let bytes = pixbuf.read_pixel_bytes();
    let raw = bytes.as_ref();
    let mut out = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &raw[y * stride..];
        for x in 0..width {
            let at = x * channels;
            let r = *row.get(at)?;
            let g = *row.get(at + 1)?;
            let b = *row.get(at + 2)?;
            let a = if channels == 4 { *row.get(at + 3)? } else { 255 };
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    Some(out)
}

/// Pure-Rust circular-avatar compositor over straight RGBA8 pixels.
///
/// - Rejects blank, nearly empty, or completely uniform flat placeholder images.
/// - Preserves full-bleed opaque square app icons edge-to-edge.
/// - Centers transparent or non-square marks inside a 90 x 90 safe box on an
///   adaptive backing (white for dark/colored marks, dark charcoal for
///   white-only marks) so marks stay crisp in both light and dark themes.
pub(crate) fn compose_avatar_rgba(rgba: &[u8], width: usize, height: usize) -> Option<Vec<u8>> {
    if width < MIN_EDGE as usize
        || height < MIN_EDGE as usize
        || rgba.len() != width.checked_mul(height)?.checked_mul(4)?
    {
        return None;
    }

    let total = width * height;
    let mut visible = 0usize;
    let first = [rgba[0], rgba[1], rgba[2], rgba[3]];
    let mut differs = false;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] >= 32 {
            visible += 1;
        }
        if !differs
            && (px[0].abs_diff(first[0]) > 4
                || px[1].abs_diff(first[1]) > 4
                || px[2].abs_diff(first[2]) > 4
                || px[3].abs_diff(first[3]) > 8)
        {
            differs = true;
        }
    }
    // Reject blank transparent stubs and flat single-color rectangles.
    if visible * 100 < total || !differs {
        return None;
    }

    let all_opaque = rgba.as_chunks::<4>().0.iter().all(|px| px[3] >= 245);

    if width == height && all_opaque {
        let mut scaled = resample_rgba(rgba, width, height, LOGO_EDGE, LOGO_EDGE);
        for px in scaled.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        return Some(scaled);
    }

    // Trim excess transparent outer border so small centered glyphs do not
    // shrink to specks inside the safe box.
    let (min_x, min_y, max_x, max_y) = visible_bounds(rgba, width, height)?;
    let crop_w = max_x - min_x + 1;
    let crop_h = max_y - min_y + 1;
    let mut cropped = Vec::with_capacity(crop_w * crop_h * 4);
    for y in min_y..=max_y {
        let start = (y * width + min_x) * 4;
        cropped.extend_from_slice(&rgba[start..start + crop_w * 4]);
    }

    let backing = adaptive_backing(&cropped);

    let longest = crop_w.max(crop_h);
    let dst_w = (crop_w * SAFE_EDGE / longest).max(1);
    let dst_h = (crop_h * SAFE_EDGE / longest).max(1);
    let scaled = resample_rgba(&cropped, crop_w, crop_h, dst_w, dst_h);

    let mut canvas = Vec::with_capacity(LOGO_EDGE * LOGO_EDGE * 4);
    for _ in 0..(LOGO_EDGE * LOGO_EDGE) {
        canvas.extend_from_slice(&[backing[0], backing[1], backing[2], 255]);
    }
    let ox = (LOGO_EDGE - dst_w) / 2;
    let oy = (LOGO_EDGE - dst_h) / 2;
    for y in 0..dst_h {
        for x in 0..dst_w {
            let src_at = (y * dst_w + x) * 4;
            let a = u32::from(scaled[src_at + 3]);
            if a == 0 {
                continue;
            }
            let dst_at = ((oy + y) * LOGO_EDGE + (ox + x)) * 4;
            let inv = 255 - a;
            for c in 0..3 {
                let blended = (u32::from(scaled[src_at + c]) * a
                    + u32::from(backing[c]) * inv
                    + 127)
                    / 255;
                canvas[dst_at + c] = blended as u8;
            }
            canvas[dst_at + 3] = 255;
        }
    }
    Some(canvas)
}

fn visible_bounds(rgba: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    for y in 0..height {
        for x in 0..width {
            let a = rgba[(y * width + x) * 4 + 3];
            if a >= 16 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    (min_x <= max_x && min_y <= max_y).then_some((min_x, min_y, max_x, max_y))
}

/// Picks a dark charcoal backing when a transparent mark is almost pure white,
/// and a crisp white backing for dark or colorful marks.
fn adaptive_backing(rgba: &[u8]) -> [u8; 3] {
    let mut lum_sum = 0.0f64;
    let mut weight_sum = 0.0f64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < 96 {
            continue;
        }
        let w = f64::from(px[3]) / 255.0;
        let lum = (0.2126 * f64::from(px[0])
            + 0.7152 * f64::from(px[1])
            + 0.0722 * f64::from(px[2]))
            / 255.0;
        lum_sum += lum * w;
        weight_sum += w;
    }
    if weight_sum == 0.0 {
        for px in rgba.as_chunks::<4>().0 {
            if px[3] < 16 {
                continue;
            }
            let w = f64::from(px[3]) / 255.0;
            let lum = (0.2126 * f64::from(px[0])
                + 0.7152 * f64::from(px[1])
                + 0.0722 * f64::from(px[2]))
                / 255.0;
            lum_sum += lum * w;
            weight_sum += w;
        }
    }
    if weight_sum > 0.0 && (lum_sum / weight_sum) > 0.82 {
        [30, 32, 37]
    } else {
        [255, 255, 255]
    }
}

/// Area-averaging downscale / bilinear upscale in premultiplied alpha so
/// transparent edges never pick up dark halo fringes.
fn resample_rgba(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return src.to_vec();
    }
    let mut out = vec![0u8; dst_w * dst_h * 4];
    if src_w >= dst_w && src_h >= dst_h {
        for dy in 0..dst_h {
            let top = dy * src_h;
            let bottom = top + src_h;
            for dx in 0..dst_w {
                let left = dx * src_w;
                let right = left + src_w;
                // Measure fractional coverage on the integer grid shared by
                // source and destination. Thin diagonals then keep their weight.
                let mut rgb = [0u64; 3];
                let mut alpha = 0u64;
                for sy in top / dst_h..bottom.div_ceil(dst_h) {
                    let wy = bottom.min((sy + 1) * dst_h) - top.max(sy * dst_h);
                    for sx in left / dst_w..right.div_ceil(dst_w) {
                        let wx = right.min((sx + 1) * dst_w) - left.max(sx * dst_w);
                        let at = (sy * src_w + sx) * 4;
                        let weight = (wx * wy) as u64 * u64::from(src[at + 3]);
                        alpha += weight;
                        for (sum, channel) in rgb.iter_mut().zip(&src[at..at + 3]) {
                            *sum += weight * u64::from(*channel);
                        }
                    }
                }
                if let Some(weight) = std::num::NonZeroU64::new(alpha) {
                    let at = (dy * dst_w + dx) * 4;
                    for (channel, sum) in out[at..at + 3].iter_mut().zip(rgb) {
                        *channel = ((sum + alpha / 2) / weight) as u8;
                    }
                    let area = (src_w * src_h) as u64;
                    out[at + 3] = ((alpha + area / 2) / area) as u8;
                }
            }
        }
        return out;
    }

    for dy in 0..dst_h {
        let fy = ((dy as f64 + 0.5) * src_h as f64 / dst_h as f64 - 0.5)
            .clamp(0.0, (src_h - 1) as f64);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(src_h - 1);
        let wy = fy - y0 as f64;
        for dx in 0..dst_w {
            let fx = ((dx as f64 + 0.5) * src_w as f64 / dst_w as f64 - 0.5)
                .clamp(0.0, (src_w - 1) as f64);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(src_w - 1);
            let wx = fx - x0 as f64;

            let samples = [
                ((y0 * src_w + x0) * 4, (1.0 - wx) * (1.0 - wy)),
                ((y0 * src_w + x1) * 4, wx * (1.0 - wy)),
                ((y1 * src_w + x0) * 4, (1.0 - wx) * wy),
                ((y1 * src_w + x1) * 4, wx * wy),
            ];
            let (mut r, mut g, mut b, mut a) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for (at, w) in samples {
                let pa = (f64::from(src[at + 3]) / 255.0) * w;
                r += f64::from(src[at]) * pa;
                g += f64::from(src[at + 1]) * pa;
                b += f64::from(src[at + 2]) * pa;
                a += pa;
            }
            let out_at = (dy * dst_w + dx) * 4;
            if a > 1e-6 {
                out[out_at] = (r / a).round().clamp(0.0, 255.0) as u8;
                out[out_at + 1] = (g / a).round().clamp(0.0, 255.0) as u8;
                out[out_at + 2] = (b / a).round().clamp(0.0, 255.0) as u8;
                out[out_at + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_blank_and_uniform_placeholder_images() {
        let blank = vec![0u8; 32 * 32 * 4];
        assert!(compose_avatar_rgba(&blank, 32, 32).is_none());

        let mut flat = Vec::with_capacity(32 * 32 * 4);
        for _ in 0..(32 * 32) {
            flat.extend_from_slice(&[200, 200, 200, 255]);
        }
        assert!(compose_avatar_rgba(&flat, 32, 32).is_none());

        assert!(compose_avatar_rgba(&vec![255u8; 8 * 8 * 4], 8, 8).is_none());
    }

    #[test]
    fn dark_transparent_logo_gets_white_backing_and_safe_padding() {
        let mut src = vec![0u8; 64 * 64 * 4];
        for y in 12..52 {
            for x in 12..52 {
                let at = (y * 64 + x) * 4;
                src[at..at + 4].copy_from_slice(&[15, 15, 15, 255]);
            }
        }
        let out = compose_avatar_rgba(&src, 64, 64).expect("normalized");
        assert_eq!(out.len(), LOGO_EDGE * LOGO_EDGE * 4);
        // Corner is crisp white backing so dark marks stay visible in dark mode.
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);
        // Center contains the dark mark.
        let center = (64 * LOGO_EDGE + 64) * 4;
        assert!(out[center] < 30 && out[center + 3] == 255);
    }

    #[test]
    fn white_transparent_logo_gets_dark_backing() {
        let mut src = vec![0u8; 64 * 64 * 4];
        for y in 12..52 {
            for x in 12..52 {
                let at = (y * 64 + x) * 4;
                src[at..at + 4].copy_from_slice(&[250, 250, 250, 255]);
            }
        }
        let out = compose_avatar_rgba(&src, 64, 64).expect("normalized");
        // Corner is dark neutral charcoal so white marks stay visible.
        assert_eq!(&out[0..4], &[30, 32, 37, 255]);
        let center = (64 * LOGO_EDGE + 64) * 4;
        assert!(out[center] > 240);
    }

    #[test]
    fn opaque_square_app_icon_stays_full_bleed() {
        let mut src = Vec::with_capacity(64 * 64 * 4);
        for y in 0..64 {
            for x in 0..64 {
                let fg = (20..44).contains(&x) && (20..44).contains(&y);
                let px = if fg {
                    [255, 255, 255, 255]
                } else {
                    [17, 122, 202, 255]
                };
                src.extend_from_slice(&px);
            }
        }
        let out = compose_avatar_rgba(&src, 64, 64).expect("normalized");
        // Corners keep the icon's own blue background instead of adding a white ring.
        assert_eq!(&out[0..4], &[17, 122, 202, 255]);
    }

    #[test]
    fn fractional_downscales_share_coverage_and_ignore_hidden_colors() {
        let stripes = [255, 255, 255, 255, 0, 0, 0, 255, 255, 255, 255, 255];
        assert_eq!(
            resample_rgba(&stripes, 3, 1, 2, 1),
            [170, 170, 170, 255, 170, 170, 170, 255]
        );
        let cutout = [0, 255, 0, 255, 255, 0, 0, 0, 0, 255, 0, 255];
        assert_eq!(
            resample_rgba(&cutout, 3, 1, 2, 1),
            [0, 255, 0, 170, 0, 255, 0, 170]
        );
    }

    #[test]
    fn svg_detection_rejects_html() {
        assert!(looks_like_svg(
            b"<svg xmlns='http://www.w3.org/2000/svg'></svg>",
            "image/svg+xml"
        ));
        assert!(looks_like_svg(
            b"<?xml version='1.0'?><svg viewBox='0 0 32 32'></svg>",
            "text/plain"
        ));
        assert!(!looks_like_svg(
            b"<!DOCTYPE html><html><body><svg></svg></body></html>",
            "text/html"
        ));
    }

    #[test]
    fn rejects_wide_banners_and_tiny_pixels() {
        assert!(!valid_dimensions(1, 1));
        assert!(!valid_dimensions(12, 12));
        assert!(!valid_dimensions(600, 100));
        assert!(valid_dimensions(32, 32));
        assert!(valid_dimensions(180, 180));
        assert!(valid_dimensions(120, 60));
    }

    #[test]
    fn pre_decode_header_checks_reject_oversized_gif_bmp_and_unsafe_svg() {
        let mut huge_gif = b"GIF89a".to_vec();
        huge_gif.extend_from_slice(&5000u16.to_le_bytes());
        huge_gif.extend_from_slice(&5000u16.to_le_bytes());
        assert!(!declared_raster_bounds_ok(&huge_gif));

        let mut ok_gif = b"GIF89a".to_vec();
        ok_gif.extend_from_slice(&64u16.to_le_bytes());
        ok_gif.extend_from_slice(&64u16.to_le_bytes());
        assert!(declared_raster_bounds_ok(&ok_gif));

        let mut huge_bmp = vec![0u8; 30];
        huge_bmp[0..2].copy_from_slice(b"BM");
        huge_bmp[18..22].copy_from_slice(&8192i32.to_le_bytes());
        huge_bmp[22..26].copy_from_slice(&8192i32.to_le_bytes());
        assert!(!declared_raster_bounds_ok(&huge_bmp));

        assert!(!is_safe_svg(b"<!DOCTYPE svg [<!ENTITY x 'boom'>]><svg/>"));
        assert!(!is_safe_svg(b"<svg><image href='https://evil.test/x.png'/></svg>"));
        assert!(is_safe_svg(b"<svg viewBox='0 0 32 32'><circle cx='16' cy='16' r='12'/></svg>"));
    }

    #[test]
    fn opaque_corners_with_transparent_interior_are_composited_not_forced_opaque() {
        // Opaque blue border with a transparent interior holding hidden red RGB.
        let mut src = vec![0u8; 64 * 64 * 4];
        for y in 0..64 {
            for x in 0..64 {
                let at = (y * 64 + x) * 4;
                let border = !(8..56).contains(&x) || !(8..56).contains(&y);
                let px = if border {
                    [20, 40, 180, 255]
                } else {
                    [255, 0, 0, 0]
                };
                src[at..at + 4].copy_from_slice(&px);
            }
        }
        let out = compose_avatar_rgba(&src, 64, 64).expect("composited");
        // Center was transparent, so it must show clean white backing rather than hidden red.
        let center = (64 * LOGO_EDGE + 64) * 4;
        assert_eq!(&out[center..center + 4], &[255, 255, 255, 255]);
    }
}
