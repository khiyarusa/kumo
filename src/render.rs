//! Page cleaning, Persian typography, styling and the KUMO end page.

use anyhow::Result;
use image::{Rgba, RgbaImage};

use crate::config::Config;
use crate::model::{classify_bubble, Bubble, Style};
use crate::text::{Rect, TextEngine, FAMILY_DISPLAY, FAMILY_NASTALIQ, FAMILY_NORMAL};

fn clamp_rect(b: &[f32; 4], w: u32, h: u32) -> Rect {
    let x0 = (b[0].clamp(0.0, 1000.0) / 1000.0 * w as f32).floor() as i32;
    let y0 = (b[1].clamp(0.0, 1000.0) / 1000.0 * h as f32).floor() as i32;
    let x1 = (b[2].clamp(0.0, 1000.0) / 1000.0 * w as f32).ceil() as i32;
    let y1 = (b[3].clamp(0.0, 1000.0) / 1000.0 * h as f32).ceil() as i32;
    let x = x0.clamp(0, w as i32 - 1);
    let y = y0.clamp(0, h as i32 - 1);
    let x1 = x1.clamp(x + 1, w as i32);
    let y1 = y1.clamp(y + 1, h as i32);
    Rect {
        x: x as f32,
        y: y as f32,
        w: (x1 - x) as f32,
        h: (y1 - y) as f32,
    }
}

fn luma(rgb: [u8; 3]) -> f32 {
    rgb[0] as f32 * 0.299 + rgb[1] as f32 * 0.587 + rgb[2] as f32 * 0.114
}

/// Most frequent quantised colour inside a rectangle (used as bubble paper colour).
pub fn dominant_color(img: &RgbaImage, r: Rect) -> [u8; 3] {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = r.x as i32;
    let y0 = r.y as i32;
    let x1 = (r.x + r.w) as i32;
    let y1 = (r.y + r.h) as i32;
    let mut bins = [0u32; 4096];
    let mut sr = [0u64; 4096];
    let mut sg = [0u64; 4096];
    let mut sb = [0u64; 4096];
    for y in y0.max(0)..y1.min(h) {
        for x in x0.max(0)..x1.min(w) {
            let p = img.get_pixel(x as u32, y as u32);
            let key = (((p[0] >> 4) as usize) << 8)
                | (((p[1] >> 4) as usize) << 4)
                | ((p[2] >> 4) as usize);
            bins[key] += 1;
            sr[key] += p[0] as u64;
            sg[key] += p[1] as u64;
            sb[key] += p[2] as u64;
        }
    }
    let mut best = 0usize;
    let mut best_n = 0u32;
    for (i, &n) in bins.iter().enumerate() {
        if n > best_n {
            best_n = n;
            best = i;
        }
    }
    if best_n == 0 {
        return [255, 255, 255];
    }
    [
        (sr[best] / best_n as u64) as u8,
        (sg[best] / best_n as u64) as u8,
        (sb[best] / best_n as u64) as u8,
    ]
}

/// Erase original lettering inside rect using a local blurred-background estimate + stroke mask + diffusion inpaint.
/// Keeps bubble outlines and artwork corners intact (no rectangular white patches).
#[cfg(test)]
pub fn clean_text_region(img: &mut RgbaImage, r: Rect) {
    clean_text_region_with_bg(img, r, None);
}

/// Same as `clean_text_region` but optionally reuses a previously measured dominant colour.
pub fn clean_text_region_with_bg(img: &mut RgbaImage, r: Rect, bg_hint: Option<[u8; 3]>) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = (r.x as i32).clamp(0, iw);
    let y0 = (r.y as i32).clamp(0, ih);
    let x1 = ((r.x + r.w) as i32).clamp(0, iw);
    let y1 = ((r.y + r.h) as i32).clamp(0, ih);
    if x1 - x0 < 4 || y1 - y0 < 4 {
        return;
    }
    // crop with padding for the local background estimate
    let pad = 10i32;
    let cx0 = (x0 - pad).max(0);
    let cy0 = (y0 - pad).max(0);
    let cx1 = (x1 + pad).min(iw);
    let cy1 = (y1 + pad).min(ih);
    let cw = (cx1 - cx0) as u32;
    let ch = (cy1 - cy0) as u32;
    let mut crop = RgbaImage::new(cw, ch);
    for yy in 0..ch {
        for xx in 0..cw {
            *crop.get_pixel_mut(xx, yy) =
                *img.get_pixel((cx0 + xx as i32) as u32, (cy0 + yy as i32) as u32);
        }
    }
    let blurred = image::imageops::blur(&crop, 4.5);
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let ox = (x0 - cx0) as usize;
    let oy = (y0 - cy0) as usize;
    let bg = bg_hint.unwrap_or_else(|| dominant_color(img, r));
    let inset_x = (bw / 60).clamp(1, 4);
    let inset_y = (bh / 60).clamp(1, 4);
    let mut mask = vec![false; bw * bh];
    let mut masked_n = 0usize;
    for yy in inset_y..bh.saturating_sub(inset_y) {
        for xx in inset_x..bw.saturating_sub(inset_x) {
            let p = img.get_pixel((x0 + xx as i32) as u32, (y0 + yy as i32) as u32);
            let b = blurred.get_pixel((ox + xx) as u32, (oy + yy) as u32);
            let dblur = (p[0] as i32 - b[0] as i32)
                .abs()
                .max((p[1] as i32 - b[1] as i32).abs())
                .max((p[2] as i32 - b[2] as i32).abs());
            // text strokes differ from the flat bubble paper or from their local background.
            // The dominant-colour test is essential for thick / glowing lettering whose
            // interiors match the local blur (the old blur-only test left ghosts inside glyphs).
            let ddom = (p[0] as i32 - bg[0] as i32)
                .abs()
                .max((p[1] as i32 - bg[1] as i32).abs())
                .max((p[2] as i32 - bg[2] as i32).abs());
            if ddom > 22 || dblur > 36 {
                mask[yy * bw + xx] = true;
                masked_n += 1;
            }
        }
    }
    if masked_n == 0 {
        return;
    }
    // connected components: drop tiny speckles
    let mut seen = vec![false; bw * bh];
    let mut mask2 = vec![false; bw * bh];
    for start in 0..bw * bh {
        if !mask[start] || seen[start] {
            continue;
        }
        let mut stack = vec![start];
        seen[start] = true;
        let mut comp = Vec::new();
        while let Some(ix) = stack.pop() {
            comp.push(ix);
            let xx = (ix % bw) as i32;
            let yy = (ix / bw) as i32;
            for (dx, dy) in [
                (-1i32, 0i32),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (-1, 1),
                (1, -1),
                (1, 1),
            ] {
                let nx = xx + dx;
                let ny = yy + dy;
                if nx < 0 || ny < 0 || nx >= bw as i32 || ny >= bh as i32 {
                    continue;
                }
                let ni = ny as usize * bw + nx as usize;
                if mask[ni] && !seen[ni] {
                    seen[ni] = true;
                    stack.push(ni);
                }
            }
        }
        // OCR / vision boxes hug the lettering tightly, so glyph components often reach the
        // sampled border. Do not discard border-touching blobs as "artwork" — that rejected
        // the whole text line in tight bubbles and left the original lettering on screen.
        if comp.len() >= 3 {
            for ix in comp {
                mask2[ix] = true;
            }
        }
    }
    mask = mask2;
    if !mask.iter().any(|&m| m) {
        return;
    }
    // dilate 5px so soft glow / antialiasing around lettering is erased too
    let mut dil = mask.clone();
    for _ in 0..5 {
        let prev = dil.clone();
        for yy in 1..bh.saturating_sub(1) {
            for xx in 1..bw.saturating_sub(1) {
                if prev[yy * bw + xx] {
                    for (dx, dy) in [
                        (-1i32, 0i32),
                        (1, 0),
                        (0, -1),
                        (0, 1),
                        (-1, -1),
                        (-1, 1),
                        (1, -1),
                        (1, 1),
                    ] {
                        let nx = (xx as i32 + dx) as usize;
                        let ny = (yy as i32 + dy) as usize;
                        dil[ny * bw + nx] = true;
                    }
                }
            }
        }
    }
    // diffusion inpaint: only masked pixels change; valid pixels stay untouched.
    // Optimised: iterate only over masked pixels with two reusable buffers (no per-pass clones).
    let masked: Vec<usize> = dil
        .iter()
        .enumerate()
        .filter_map(|(i, &m)| if m { Some(i) } else { None })
        .collect();
    if masked.is_empty() {
        return;
    }
    let read_px = |xx: usize, yy: usize| -> [u8; 4] {
        let p = img.get_pixel((x0 + xx as i32) as u32, (y0 + yy as i32) as u32);
        [p[0], p[1], p[2], p[3]]
    };
    // Very dense masks (bold/glowing lettering filling most of the box) are flattened to the
    // dominant paper colour, matching the legacy scanlation cleaner and avoiding any glow ghost.
    let density = masked.len() as f32 / (bw * bh).max(1) as f32;
    if density > 0.60 {
        for yy in 0..bh {
            for xx in 0..bw {
                *img.get_pixel_mut((x0 + xx as i32) as u32, (y0 + yy as i32) as u32) =
                    Rgba([bg[0], bg[1], bg[2], 255]);
            }
        }
        return;
    }
    // Fill erased pixels from their surrounding colours: linear interpolation along rows and
    // columns (averaged) plus a few smoothing passes. This removes the lettering AND its glow
    // while preserving smooth paper/panel gradients — no flat blobs and no leftover ghost.
    let mut pixels: Vec<[u8; 4]> = (0..bw * bh).map(|i| read_px(i % bw, i / bw)).collect();
    let bg_px = [bg[0], bg[1], bg[2], 255u8];
    let mut h_est: Vec<Option<[f32; 3]>> = vec![None; bw * bh];
    let mut v_est: Vec<Option<[f32; 3]>> = vec![None; bw * bh];
    for y in 0..bh {
        let mut x = 0usize;
        while x < bw {
            if !dil[y * bw + x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < bw && dil[y * bw + x] {
                x += 1;
            }
            let end = x;
            let left = if start > 0 {
                Some(pixels[y * bw + start - 1])
            } else {
                None
            };
            let right = if end < bw {
                Some(pixels[y * bw + end])
            } else {
                None
            };
            let (lc, rc) = match (left, right) {
                (Some(l), Some(r)) => (l, r),
                (Some(l), None) => (l, l),
                (None, Some(r)) => (r, r),
                (None, None) => continue,
            };
            let span = (end - start + 1) as f32;
            for (k, xx) in (start..end).enumerate() {
                let t = (k as f32 + 1.0) / span;
                h_est[y * bw + xx] = Some([
                    lc[0] as f32 * (1.0 - t) + rc[0] as f32 * t,
                    lc[1] as f32 * (1.0 - t) + rc[1] as f32 * t,
                    lc[2] as f32 * (1.0 - t) + rc[2] as f32 * t,
                ]);
            }
        }
    }
    for x in 0..bw {
        let mut y = 0usize;
        while y < bh {
            if !dil[y * bw + x] {
                y += 1;
                continue;
            }
            let start = y;
            while y < bh && dil[y * bw + x] {
                y += 1;
            }
            let end = y;
            let top = if start > 0 {
                Some(pixels[(start - 1) * bw + x])
            } else {
                None
            };
            let bot = if end < bh {
                Some(pixels[end * bw + x])
            } else {
                None
            };
            let (tc, bc) = match (top, bot) {
                (Some(t), Some(b)) => (t, b),
                (Some(t), None) => (t, t),
                (None, Some(b)) => (b, b),
                (None, None) => continue,
            };
            let span = (end - start + 1) as f32;
            for (k, yy) in (start..end).enumerate() {
                let t = (k as f32 + 1.0) / span;
                v_est[yy * bw + x] = Some([
                    tc[0] as f32 * (1.0 - t) + bc[0] as f32 * t,
                    tc[1] as f32 * (1.0 - t) + bc[1] as f32 * t,
                    tc[2] as f32 * (1.0 - t) + bc[2] as f32 * t,
                ]);
            }
        }
    }
    for &idx in &masked {
        let c = match (h_est[idx], v_est[idx]) {
            (Some(h), Some(v)) => [
                ((h[0] + v[0]) * 0.5).round() as u8,
                ((h[1] + v[1]) * 0.5).round() as u8,
                ((h[2] + v[2]) * 0.5).round() as u8,
                255,
            ],
            (Some(h), None) => [
                h[0].round() as u8,
                h[1].round() as u8,
                h[2].round() as u8,
                255,
            ],
            (None, Some(v)) => [
                v[0].round() as u8,
                v[1].round() as u8,
                v[2].round() as u8,
                255,
            ],
            (None, None) => bg_px,
        };
        pixels[idx] = c;
    }
    let mut next = pixels.clone();
    for _pass in 0..6 {
        next.copy_from_slice(&pixels);
        for &idx in &masked {
            let xx = (idx % bw) as i32;
            let yy = (idx / bw) as i32;
            let mut sum = [0u32; 4];
            let mut n = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = xx + dx;
                    let ny = yy + dy;
                    if nx < 0 || ny < 0 || nx >= bw as i32 || ny >= bh as i32 {
                        continue;
                    }
                    let q = pixels[ny as usize * bw + nx as usize];
                    sum[0] += q[0] as u32;
                    sum[1] += q[1] as u32;
                    sum[2] += q[2] as u32;
                    sum[3] += q[3] as u32;
                    n += 1;
                }
            }
            if n > 0 {
                let avg = |s: u32| (s / n) as u8;
                next[idx] = [avg(sum[0]), avg(sum[1]), avg(sum[2]), avg(sum[3])];
            }
        }
        std::mem::swap(&mut pixels, &mut next);
    }
    for yy in 0..bh {
        for xx in 0..bw {
            let idx = yy * bw + xx;
            if dil[idx] {
                let p = [pixels[idx][0], pixels[idx][1], pixels[idx][2], 255];
                *img.get_pixel_mut((x0 + xx as i32) as u32, (y0 + yy as i32) as u32) = Rgba(p);
            }
        }
    }
}

fn blend(img: &mut RgbaImage, x: i32, y: i32, c: [u8; 4]) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    if x < 0 || y < 0 || x >= iw || y >= ih {
        return;
    }
    let a = c[3] as f32 / 255.0;
    if a <= 0.0 {
        return;
    }
    let p = img.get_pixel_mut(x as u32, y as u32);
    let da = p[3] as f32 / 255.0;
    let out_a = a + da * (1.0 - a);
    if out_a <= 0.0001 {
        return;
    }
    for i in 0..3 {
        p[i] = ((c[i] as f32 * a + p[i] as f32 * da * (1.0 - a)) / out_a).round() as u8;
    }
    p[3] = (out_a * 255.0).round() as u8;
}

/// Rounded translucent dark glass plate behind free-art / narration text.
pub fn draw_plate(img: &mut RgbaImage, r: Rect, pad: f32) {
    let x0 = (r.x - pad) as i32;
    let y0 = (r.y - pad * 0.8) as i32;
    let x1 = (r.x + r.w + pad) as i32;
    let y1 = (r.y + r.h + pad * 0.8) as i32;
    let rad = (((x1 - x0).min(y1 - y0)) as f32 * 0.22).clamp(6.0, 18.0);
    let fill = [8u8, 12, 26, 246];
    let border = [125u8, 175, 255, 120];
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = if (x as f32) < x0 as f32 + rad {
                x0 as f32 + rad - x as f32
            } else if (x as f32) > x1 as f32 - rad {
                x as f32 - (x1 as f32 - rad)
            } else {
                0.0
            };
            let dy = if (y as f32) < y0 as f32 + rad {
                y0 as f32 + rad - y as f32
            } else if (y as f32) > y1 as f32 - rad {
                y as f32 - (y1 as f32 - rad)
            } else {
                0.0
            };
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > rad + 1.0 {
                continue;
            }
            // anti-aliased edge
            let edge = (rad + 1.0 - dist).clamp(0.0, 1.0);
            let on_border = (dist - (rad - 2.0)).abs() <= 1.0;
            let mut c = fill;
            if on_border {
                c = border;
            }
            c[3] = (c[3] as f32 * edge) as u8;
            blend(img, x, y, c);
        }
    }
}

/// Fraction of sampled pixels inside `r` that differ strongly from the dominant colour.
/// Used to decide when text needs a contrast halo on busy artwork.
#[allow(dead_code)]
pub fn region_busy(img: &RgbaImage, r: Rect) -> f32 {
    let bg = dominant_color(img, r);
    region_busy_with_bg(img, r, bg)
}

/// Busyness measurement using an already known dominant colour (avoids a second rect scan).
pub fn region_busy_with_bg(img: &RgbaImage, r: Rect, bg: [u8; 3]) -> f32 {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = (r.x as i32).clamp(0, iw);
    let y0 = (r.y as i32).clamp(0, ih);
    let x1 = ((r.x + r.w) as i32).clamp(0, iw);
    let y1 = ((r.y + r.h) as i32).clamp(0, ih);
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let step = ((x1 - x0).min(y1 - y0) / 36).clamp(2, 8);
    let mut total = 0u32;
    let mut busy = 0u32;
    let mut y = y0;
    while y < y1 {
        let mut x = x0;
        while x < x1 {
            let p = img.get_pixel(x as u32, y as u32);
            let d = (p[0] as i32 - bg[0] as i32)
                .abs()
                .max((p[1] as i32 - bg[1] as i32).abs())
                .max((p[2] as i32 - bg[2] as i32).abs());
            if d > 70 {
                busy += 1;
            }
            total += 1;
            x += step;
        }
        y += step;
    }
    if total == 0 {
        0.0
    } else {
        busy as f32 / total as f32
    }
}

/// Bilinear-rotate a transparent text layer (positive degrees = clockwise on screen).
fn rotate_layer(src: &RgbaImage, deg: f32) -> RgbaImage {
    let w = src.width() as i32;
    let h = src.height() as i32;
    let mut out = RgbaImage::from_pixel(src.width(), src.height(), Rgba([0, 0, 0, 0]));
    let rad = deg.to_radians();
    let (sn, cs) = (rad.sin(), rad.cos());
    let cx = (w as f32 - 1.0) / 2.0;
    let cy = (h as f32 - 1.0) / 2.0;
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            // inverse mapping (source = R(-deg) * dst)
            let sx = cx + dx * cs + dy * sn;
            let sy = cy - dx * sn + dy * cs;
            if sx < -1.0 || sy < -1.0 || sx > w as f32 || sy > h as f32 {
                continue;
            }
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let mut acc = [0f32; 3];
            let mut a_acc = 0f32;
            let mut w_acc = 0f32;
            for (ox, oy, wgt) in [
                (0, 0, (1.0 - fx) * (1.0 - fy)),
                (1, 0, fx * (1.0 - fy)),
                (0, 1, (1.0 - fx) * fy),
                (1, 1, fx * fy),
            ] {
                if wgt <= 0.0 {
                    continue;
                }
                let px = x0 + ox;
                let py = y0 + oy;
                if px < 0 || py < 0 || px >= w || py >= h {
                    continue;
                }
                let p = src.get_pixel(px as u32, py as u32);
                let a = p[3] as f32 * wgt;
                acc[0] += p[0] as f32 * a;
                acc[1] += p[1] as f32 * a;
                acc[2] += p[2] as f32 * a;
                a_acc += a;
                w_acc += wgt;
            }
            if a_acc > 1.0 && w_acc > 0.001 {
                out.put_pixel(
                    x as u32,
                    y as u32,
                    Rgba([
                        (acc[0] / a_acc).round() as u8,
                        (acc[1] / a_acc).round() as u8,
                        (acc[2] / a_acc).round() as u8,
                        (a_acc / w_acc).clamp(0.0, 255.0).round() as u8,
                    ]),
                );
            }
        }
    }
    out
}

fn blend_layer(img: &mut RgbaImage, layer: &RgbaImage, ox: i32, oy: i32) {
    for (x, y, p) in layer.enumerate_pixels() {
        if p[3] > 2 {
            blend(img, ox + x as i32, oy + y as i32, [p[0], p[1], p[2], p[3]]);
        }
    }
}

/// Glass plate rendered on a transparent layer, rotated around its centre and blended in.
fn draw_plate_rotated(img: &mut RgbaImage, r: Rect, pad: f32, deg: f32) {
    let margin = pad.ceil() as i32 + 2;
    let lw = (r.w.ceil() as i32 + margin * 2).max(8) as u32;
    let lh = (r.h.ceil() as i32 + margin * 2).max(8) as u32;
    let mut layer = RgbaImage::from_pixel(lw, lh, Rgba([0, 0, 0, 0]));
    let lrect = Rect {
        x: margin as f32,
        y: margin as f32,
        w: r.w,
        h: r.h,
    };
    draw_plate(&mut layer, lrect, pad);
    let rotated = rotate_layer(&layer, deg);
    let ox = r.x.round() as i32 - margin;
    let oy = r.y.round() as i32 - margin;
    blend_layer(img, &rotated, ox, oy);
}

#[derive(Debug, Clone)]
pub struct RenderStats {
    pub bubbles: usize,
    pub min_font: f32,
    /// Indices (into the passed bubble slice) of lines that overflowed even at minimum size.
    pub overflow: Vec<usize>,
}

/// Render all translated bubbles onto a page image.
pub fn render_page(
    mut img: RgbaImage,
    bubbles: &[Bubble],
    te: &mut TextEngine,
    _cfg: &Config,
) -> Result<(RgbaImage, RenderStats)> {
    let (w, h) = (img.width(), img.height());
    let mut drawn = 0usize;
    let mut min_font = 999.0f32;
    let mut overflow: Vec<usize> = Vec::new();
    for (bi, b) in bubbles.iter().enumerate() {
        if b.skip {
            continue;
        }
        let t = b.translation().trim();
        if t.is_empty() {
            continue;
        }
        let rect = clamp_rect(&b.bbox, w, h);
        let style = classify_bubble(b);
        let kind = b.effective_kind();
        let plate = matches!(style, Style::Sfx | Style::Thought | Style::Ending)
            || matches!(kind, "narration" | "sfx");
        let bg = dominant_color(&img, rect);
        let bg_light = luma(bg) > 128.0;
        let rot = if b.rotation.is_finite() {
            b.rotation.clamp(-45.0, 45.0)
        } else {
            0.0
        };
        let (family, weight, line_factor, color, max_lines, shadow) = if plate {
            // remove original lettering under the translucent glass plate so nothing ghosts through
            if matches!(style, Style::Sfx | Style::Thought) {
                clean_text_region_with_bg(&mut img, rect, Some(bg));
            }
            if rot.abs() >= 2.0 {
                draw_plate_rotated(&mut img, rect, rect.w * 0.035 + 6.0, rot);
            } else {
                draw_plate(&mut img, rect, rect.w * 0.035 + 6.0);
            }
            match style {
                Style::Sfx => (FAMILY_DISPLAY, 400, 1.25, [224u8, 179, 255, 255], 3, false),
                Style::Ending => (FAMILY_NASTALIQ, 400, 2.0, [238u8, 244, 248, 255], 2, false),
                Style::Thought => (FAMILY_NORMAL, 400, 1.55, [216u8, 226, 232, 255], 6, false),
                _ => (FAMILY_NORMAL, 700, 1.45, [244u8, 248, 255, 255], 6, false),
            }
        } else {
            clean_text_region_with_bg(&mut img, rect, Some(bg));
            match style {
                Style::System => (
                    FAMILY_NORMAL,
                    700,
                    1.4,
                    if bg_light {
                        [11u8, 79, 179, 255]
                    } else {
                        [226u8, 240, 255, 255]
                    },
                    // system/status panels can hold a title plus several paragraphs
                    18,
                    false,
                ),
                Style::Shout => (
                    FAMILY_DISPLAY,
                    400,
                    1.3,
                    if bg_light {
                        [198u8, 40, 40, 255]
                    } else {
                        [255u8, 138, 128, 255]
                    },
                    4,
                    false,
                ),
                Style::Profane => (
                    FAMILY_DISPLAY,
                    400,
                    1.3,
                    if bg_light {
                        [183u8, 28, 28, 255]
                    } else {
                        [255u8, 138, 128, 255]
                    },
                    4,
                    false,
                ),
                Style::Thought => (
                    FAMILY_NORMAL,
                    400,
                    1.55,
                    if bg_light {
                        [69u8, 90, 100, 255]
                    } else {
                        [216u8, 226, 232, 255]
                    },
                    5,
                    false,
                ),
                _ => (
                    FAMILY_NORMAL,
                    700,
                    1.45,
                    if bg_light {
                        [17u8, 17, 17, 255]
                    } else {
                        [244u8, 248, 255, 255]
                    },
                    6,
                    bg_light,
                ),
            }
        };
        // keep padding inside the box
        let pad_x = (rect.w * 0.035).max(2.0);
        let pad_y = (rect.h * 0.03).max(2.0);
        let inner = Rect {
            x: rect.x + pad_x,
            y: rect.y + pad_y,
            w: rect.w - pad_x * 2.0,
            h: rect.h - pad_y * 2.0,
        };
        let max_size = (rect.h * 0.55)
            .clamp(20.0, 96.0)
            .min(rect.w * 0.5)
            .max(18.0);
        // contrast halo when the text sits directly on busy artwork (never on glass plates)
        let outline = if !plate && region_busy_with_bg(&img, rect, bg) > 0.22 {
            Some(if bg_light {
                [255u8, 255, 255, 210]
            } else {
                [4u8, 6, 14, 235]
            })
        } else {
            None
        };
        let (px, fits) = if rot.abs() >= 2.0 && rect.w >= 16.0 && rect.h >= 16.0 {
            // rotated/tilted bubble: render on a transparent layer, rotate, then alpha-blend
            let lw = rect.w.ceil() as u32;
            let lh = rect.h.ceil() as u32;
            let mut layer = RgbaImage::from_pixel(lw, lh, Rgba([0, 0, 0, 0]));
            let layer_rect = Rect {
                x: pad_x,
                y: pad_y,
                w: (lw as f32 - 2.0 * pad_x).max(4.0),
                h: (lh as f32 - 2.0 * pad_y).max(4.0),
            };
            let r = te.draw_fitted_checked(
                &mut layer,
                t,
                layer_rect,
                family,
                weight,
                color,
                max_size,
                8.0,
                line_factor,
                max_lines,
                shadow,
                outline,
            );
            let rotated = rotate_layer(&layer, rot);
            blend_layer(
                &mut img,
                &rotated,
                rect.x.round() as i32,
                rect.y.round() as i32,
            );
            r
        } else {
            te.draw_fitted_checked(
                &mut img,
                t,
                inner,
                family,
                weight,
                color,
                max_size,
                8.0,
                line_factor,
                max_lines,
                shadow,
                outline,
            )
        };
        min_font = min_font.min(px);
        if !fits {
            overflow.push(bi);
        }
        drawn += 1;
    }
    Ok((
        img,
        RenderStats {
            bubbles: drawn,
            min_font: if drawn == 0 { 0.0 } else { min_font },
            overflow,
        },
    ))
}

/// Build a clean, fully procedural KUMO end page (or use a configured custom image and overlay credits).
pub fn make_end_page(cfg: &Config, te: &mut TextEngine) -> RgbaImage {
    let (w, h) = (1080u32, 1920u32);
    let b = &cfg.branding;
    // custom image if configured
    let mut img = if !b.end_page_image.trim().is_empty()
        && std::path::Path::new(&b.end_page_image).exists()
    {
        match image::open(&b.end_page_image) {
            Ok(im) => {
                let rgb = im.to_rgb8();
                let (iw, ih) = rgb.dimensions();
                let scale = (w as f32 / iw as f32).max(h as f32 / ih as f32);
                let nw = (iw as f32 * scale).ceil() as u32;
                let nh = (ih as f32 * scale).ceil() as u32;
                let resized =
                    image::imageops::resize(&rgb, nw, nh, image::imageops::FilterType::CatmullRom);
                let ox = (nw - w) / 2;
                let oy = (nh - h) / 2;
                image::DynamicImage::ImageRgb8(
                    image::imageops::crop_imm(&resized, ox, oy, w, h).to_image(),
                )
                .to_rgba8()
            }
            Err(_) => aura_background(w, h),
        }
    } else {
        aura_background(w, h)
    };
    // readability shade at bottom
    for y in 0..h {
        let t = if y > 1150 {
            ((y - 1150) as f32 / (h - 1150) as f32).powf(1.35)
        } else {
            0.0
        };
        if t > 0.0 {
            let a = (t * 0.88 * 255.0) as u8;
            for x in 0..w {
                let p = img.get_pixel_mut(x, y);
                let ia = 1.0 - a as f32 / 255.0;
                p[0] = (p[0] as f32 * ia + 3.0 * (1.0 - ia)) as u8;
                p[1] = (p[1] as f32 * ia + 4.0 * (1.0 - ia)) as u8;
                p[2] = (p[2] as f32 * ia + 10.0 * (1.0 - ia)) as u8;
                p[3] = 255;
            }
        }
    }
    // top brand
    let white = [244u8, 249, 255, 255];
    let cyan = [191u8, 227, 255, 255];
    let gold = [255u8, 209, 102, 255];
    te.draw_fixed(
        &mut img,
        "KUMO SCANLATION",
        w as f32 / 2.0,
        86.0,
        900.0,
        FAMILY_NORMAL,
        700,
        cyan,
        24.0,
        1.3,
    );
    // center glow title
    let cx = w as f32 / 2.0;
    let title_top = 560.0;
    let _ = te.draw_fixed(
        &mut img,
        "KUMO",
        cx + 3.0,
        title_top + 4.0,
        900.0,
        FAMILY_DISPLAY,
        400,
        [20u8, 60, 180, 120],
        170.0,
        1.05,
    );
    te.draw_fixed(
        &mut img,
        "KUMO",
        cx,
        title_top,
        900.0,
        FAMILY_DISPLAY,
        400,
        white,
        170.0,
        1.05,
    );
    te.draw_fixed(
        &mut img,
        "SCAN & TRANSLATION",
        cx,
        title_top + 175.0,
        900.0,
        FAMILY_NORMAL,
        700,
        cyan,
        26.0,
        1.25,
    );
    // join title (Nastaliq)
    let join_title = if b.end_page_title.trim().is_empty() {
        "به ما بپیوندید"
    } else {
        b.end_page_title.trim()
    };
    let jt_top = 840.0;
    let _ = te.draw_fixed(
        &mut img,
        join_title,
        cx + 3.0,
        jt_top + 4.0,
        920.0,
        FAMILY_NASTALIQ,
        400,
        [40u8, 16, 0, 160],
        108.0,
        1.95,
    );
    let jh = te.draw_fixed(
        &mut img,
        join_title,
        cx,
        jt_top,
        920.0,
        FAMILY_NASTALIQ,
        400,
        gold,
        108.0,
        1.95,
    );
    let mut y = jt_top + jh.max(120.0) + 10.0;
    // divider
    for x in (cx - 150.0) as u32..=(cx + 150.0) as u32 {
        let d = ((x as f32 - cx).abs()) / 150.0;
        let a = ((1.0 - d).max(0.0) * 210.0) as u8;
        let p = img.get_pixel_mut(x, (y + 14.0) as u32);
        *p = Rgba([255, 215, 130, a.max(p[3] as u8)]);
        p[3] = p[3].max(a);
    }
    y += 52.0;
    let team = if b.team_name.trim().is_empty() {
        "KUMO"
    } else {
        b.team_name.trim()
    };
    let team_line = format!("تیم ترجمه و اسکن {team}");
    let th = te.draw_fixed(
        &mut img,
        &team_line,
        cx,
        y,
        900.0,
        FAMILY_NORMAL,
        700,
        white,
        42.0,
        1.45,
    );
    y += th + 10.0;
    let desc = "ترجمه، استایل و اسکن حرفه‌ای مانهوا و مانگا";
    let dh = te.draw_fixed(
        &mut img,
        desc,
        cx,
        y,
        900.0,
        FAMILY_NORMAL,
        400,
        [222u8, 232, 252, 220],
        24.0,
        1.5,
    );
    y += dh + 34.0;
    // chips / handles
    let channel = if b.channel.trim().is_empty() {
        "@KUMOMANGWA"
    } else {
        b.channel.trim()
    };
    let creator = if b.creator.trim().is_empty() {
        "@Mozrd"
    } else {
        b.creator.trim()
    };
    let line = format!("کانال: \u{2066}{channel}\u{2069}   •   سازنده: \u{2066}{creator}\u{2069}");
    let _ = te.draw_fixed(
        &mut img,
        &line,
        cx + 2.0,
        y + 3.0,
        950.0,
        FAMILY_NORMAL,
        700,
        [0u8, 0, 0, 180],
        30.0,
        1.5,
    );
    let _ = te.draw_fixed(
        &mut img,
        &line,
        cx,
        y,
        950.0,
        FAMILY_NORMAL,
        700,
        white,
        30.0,
        1.5,
    );
    y += 76.0;
    if !b.end_page_note.trim().is_empty() {
        te.draw_fixed(
            &mut img,
            b.end_page_note.trim(),
            cx,
            y,
            920.0,
            FAMILY_NORMAL,
            400,
            [214u8, 224, 246, 190],
            22.0,
            1.6,
        );
    }
    // footer small
    te.draw_fixed(
        &mut img,
        "made with KUMO · kumo studio",
        cx,
        h as f32 - 64.0,
        900.0,
        FAMILY_NORMAL,
        400,
        [180u8, 195, 225, 130],
        18.0,
        1.3,
    );
    img
}

pub fn aura_background(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::new(w, h);
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.42;
    let mut seed: u32 = 0x4b554d4f;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) as f32 / 16777216.0
    };
    // deterministic stars
    let stars: Vec<(f32, f32, f32, f32)> = (0..430)
        .map(|_| {
            (
                next() * w as f32,
                next() * h as f32,
                next() * 1.8 + 0.3,
                next() * 0.65 + 0.1,
            )
        })
        .collect();
    let particles: Vec<(f32, f32, f32)> = (0..120)
        .map(|_| {
            let ang = next() * std::f32::consts::TAU;
            let rad = 100.0 + next() * 460.0;
            (
                cx + ang.cos() * rad,
                cy + ang.sin() * rad * 0.72,
                next() * 2.6 + 0.6,
            )
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32;
            let fy = y as f32;
            let dx = fx - cx;
            let dy = fy - cy;
            let d = (dx * dx + dy * dy).sqrt();
            // deep space base
            let mut r = 4.0f32;
            let mut g = 5.0f32;
            let mut b = 12.0f32;
            // outer violet glow
            let g1 = (1.0 - (d / 780.0).min(1.0)).powf(2.2);
            r += g1 * 32.0;
            g += g1 * 28.0;
            b += g1 * 112.0;
            // cyan inner halo
            let g2 = (1.0 - (d / 380.0).min(1.0)).powf(2.6);
            r += g2 * 40.0;
            g += g2 * 120.0;
            b += g2 * 205.0;
            // core
            let g3 = (1.0 - (d / 120.0).min(1.0)).powf(2.0);
            r += g3 * 190.0;
            g += g3 * 210.0;
            b += g3 * 230.0;
            img.put_pixel(
                x,
                y,
                Rgba([
                    r.min(255.0) as u8,
                    g.min(255.0) as u8,
                    b.min(255.0) as u8,
                    255,
                ]),
            );
        }
    }
    for (sx, sy, sr, sa) in stars {
        let x = sx as i32;
        let y = sy as i32;
        if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
            let c = [190u8, 225, 255, (sa * 255.0) as u8];
            blend(&mut img, x, y, c);
            if sr > 1.5 {
                blend(&mut img, x + 1, y, [180, 215, 255, (sa * 140.0) as u8]);
                blend(&mut img, x, y + 1, [180, 215, 255, (sa * 140.0) as u8]);
            }
        }
    }
    for (px, py, pr) in particles {
        let rad = pr.ceil() as i32;
        for oy in -rad..=rad {
            for ox in -rad..=rad {
                let dd = ((ox * ox + oy * oy) as f32).sqrt();
                if dd <= pr {
                    let a = ((1.0 - dd / (pr + 0.5)) * 230.0) as u8;
                    let c = if (ox + oy) % 2 == 0 {
                        [150u8, 220, 255, a]
                    } else {
                        [166u8, 130, 255, a]
                    };
                    blend(&mut img, px as i32 + ox, py as i32 + oy, c);
                }
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleans_tight_bold_lettering_without_ghosts() {
        // dark bubble with thick yellow lettering filling most of a tight box
        let mut img = RgbaImage::from_pixel(140, 90, Rgba([18, 16, 8, 255]));
        for y in 16..74 {
            for x in 14..126 {
                *img.get_pixel_mut(x, y) = Rgba([240, 196, 60, 255]);
            }
        }
        clean_text_region_with_bg(
            &mut img,
            Rect {
                x: 10.0,
                y: 12.0,
                w: 120.0,
                h: 66.0,
            },
            Some([18, 16, 8]),
        );
        let p = img.get_pixel(70, 45);
        assert!(
            p[0] < 80 && p[1] < 80,
            "thick lettering interior must be erased, got {p:?}"
        );
        // glyph touching the sampled border of a tight box must still be erased
        let mut img2 = RgbaImage::from_pixel(140, 70, Rgba([245, 245, 248, 255]));
        for y in 12..58 {
            for x in 40..52 {
                *img2.get_pixel_mut(x, y) = Rgba([20, 20, 20, 255]);
            }
        }
        clean_text_region_with_bg(
            &mut img2,
            Rect {
                x: 14.0,
                y: 12.0,
                w: 112.0,
                h: 46.0,
            },
            Some([245, 245, 248]),
        );
        let q = img2.get_pixel(46, 35);
        assert!(
            q[0] > 180,
            "border-touching glyph must be erased, got {q:?}"
        );
    }

    #[test]
    fn dominant_colour_and_plate() {
        let mut img = RgbaImage::from_pixel(60, 60, Rgba([240, 240, 245, 255]));
        for y in 20..40 {
            for x in 20..40 {
                *img.get_pixel_mut(x, y) = Rgba([20, 20, 20, 255]);
            }
        }
        let bg = dominant_color(
            &img,
            Rect {
                x: 0.0,
                y: 0.0,
                w: 60.0,
                h: 60.0,
            },
        );
        assert!(bg[0] > 220);
        clean_text_region(
            &mut img,
            Rect {
                x: 10.0,
                y: 10.0,
                w: 40.0,
                h: 40.0,
            },
        );
        let p = img.get_pixel(30, 30);
        assert!(
            p[0] > 180,
            "lettering should be filled from the paper colour"
        );
        let mut img2 = RgbaImage::from_pixel(120, 80, Rgba([30, 40, 70, 255]));
        draw_plate(
            &mut img2,
            Rect {
                x: 20.0,
                y: 20.0,
                w: 60.0,
                h: 30.0,
            },
            6.0,
        );
        assert!(img2.get_pixel(60, 40)[2] < 80);
    }
}
