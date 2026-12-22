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

/// Robust paper/background colour for a bubble: per-channel median over the text box.
///
/// Two candidate regions are sampled: the box plus a small outward pad (finds paper around a tight
/// OCR box even when bold lettering fills most of the box) and the central inscribed part of the
/// box (finds paper inside a full-bubble box whose corners/padding contain dark artwork). The
/// brighter median wins, because speech-bubble paper is light; this fixes both failure modes
/// without being fooled by dark text or surrounding artwork.
pub fn paper_background(img: &RgbaImage, r: Rect) -> [u8; 3] {
    fn median_region(img: &RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32) -> Option<[u8; 3]> {
        let iw = img.width() as i32;
        let ih = img.height() as i32;
        let x0 = x0.clamp(0, iw);
        let y0 = y0.clamp(0, ih);
        let x1 = x1.clamp(0, iw);
        let y1 = y1.clamp(0, ih);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut rs: Vec<u8> = Vec::new();
        let mut gs: Vec<u8> = Vec::new();
        let mut bs: Vec<u8> = Vec::new();
        let step = (((x1 - x0) * (y1 - y0)) / 40_000).max(1);
        let mut counter = 0i32;
        let mut y = y0;
        while y < y1 {
            let mut x = x0;
            while x < x1 {
                if counter % step == 0 {
                    let p = img.get_pixel(x as u32, y as u32);
                    rs.push(p[0]);
                    gs.push(p[1]);
                    bs.push(p[2]);
                }
                counter += 1;
                x += 1;
            }
            y += 1;
        }
        if rs.is_empty() {
            return None;
        }
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let mid = rs.len() / 2;
        Some([rs[mid], gs[mid], bs[mid]])
    }

    let pad = (r.w.min(r.h) * 0.12).clamp(8.0, 24.0) as i32;
    let pad_bg = median_region(
        img,
        r.x as i32 - pad,
        r.y as i32 - pad,
        (r.x + r.w) as i32 + pad,
        (r.y + r.h) as i32 + pad,
    );
    let inset_x = (r.w * 0.18).max(1.0);
    let inset_y = (r.h * 0.18).max(1.0);
    let inner_bg = median_region(
        img,
        (r.x + inset_x) as i32,
        (r.y + inset_y) as i32,
        (r.x + r.w - inset_x) as i32,
        (r.y + r.h - inset_y) as i32,
    );
    match (pad_bg, inner_bg) {
        (Some(a), Some(b)) => {
            if luma(b) > luma(a) {
                b
            } else {
                a
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => dominant_color(img, r),
    }
}

/// Erase original lettering inside `r` using the current image as both source and target.
#[cfg(test)]
pub fn clean_text_region(img: &mut RgbaImage, r: Rect) {
    let orig = img.clone();
    clean_bubble_lettering(img, &orig, r, None);
}

/// Legacy test wrapper: copies the image so detection and inpainting never see a half-cleaned page.
#[cfg(test)]
pub fn clean_text_region_with_bg(img: &mut RgbaImage, r: Rect, bg_hint: Option<[u8; 3]>) {
    let orig = img.clone();
    clean_bubble_lettering(img, &orig, r, bg_hint);
}

fn rgb_dist(a: [u8; 3], b: [u8; 3]) -> i32 {
    (a[0] as i32 - b[0] as i32)
        .abs()
        .max((a[1] as i32 - b[1] as i32).abs())
        .max((a[2] as i32 - b[2] as i32).abs())
}

#[derive(Clone, Copy)]
struct BlobInfo {
    area: usize,
    touches_border: bool,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

/// Connected-component labelling for a boolean mask (4- or 8-connected).
fn label_blobs(mask: &[bool], w: usize, h: usize, conn8: bool) -> (Vec<u32>, Vec<BlobInfo>) {
    let n = w * h;
    let mut labels = vec![0u32; n];
    let mut infos = vec![BlobInfo {
        area: 0,
        touches_border: false,
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    }];
    let neigh4 = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)];
    let neigh8 = [
        (-1i32, -1i32),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    let neigh: &[(i32, i32)] = if conn8 { &neigh8 } else { &neigh4 };
    let mut stack: Vec<u32> = Vec::new();
    for start in 0..n {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        let id = infos.len() as u32;
        let mut info = BlobInfo {
            area: 0,
            touches_border: false,
            x0: w,
            y0: h,
            x1: 0,
            y1: 0,
        };
        labels[start] = id;
        stack.push(start as u32);
        while let Some(idx) = stack.pop() {
            let i = idx as usize;
            let x = i % w;
            let y = i / w;
            info.area += 1;
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                info.touches_border = true;
            }
            if x < info.x0 {
                info.x0 = x;
            }
            if x > info.x1 {
                info.x1 = x;
            }
            if y < info.y0 {
                info.y0 = y;
            }
            if y > info.y1 {
                info.y1 = y;
            }
            for &(dx, dy) in neigh {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                if mask[j] && labels[j] == 0 {
                    labels[j] = id;
                    stack.push(j as u32);
                }
            }
        }
        infos.push(info);
    }
    (labels, infos)
}

/// Relax unknown pixels (weight == 0) by averaging their neighbours; known pixels stay fixed.
fn relax_unknown(w: usize, h: usize, wt: &[f32], colors: &mut Vec<[f32; 3]>, iters: usize) {
    if w == 0 || h == 0 {
        return;
    }
    let mut tmp = colors.clone();
    for _ in 0..iters {
        tmp.copy_from_slice(colors);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if wt[i] > 0.0 {
                    continue;
                }
                let mut s = [0f32; 3];
                let mut n = 0.0f32;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                            continue;
                        }
                        let q = colors[ny as usize * w + nx as usize];
                        s[0] += q[0];
                        s[1] += q[1];
                        s[2] += q[2];
                        n += 1.0;
                    }
                }
                if n > 0.0 {
                    tmp[i] = [s[0] / n, s[1] / n, s[2] / n];
                }
            }
        }
        std::mem::swap(colors, &mut tmp);
    }
}

/// Multi-scale (pyramid) harmonic inpainting: fills `target` pixels of `px` smoothly using
/// **only** colours from `valid` pixels. Large holes are solved coarse-to-fine, preserving
/// paper gradients without flat patches or colours bleeding in from outside the bubble.
fn pyramid_fill(
    px: &mut [[u8; 3]],
    valid: &[bool],
    target: &[bool],
    w: usize,
    h: usize,
    fallback: [u8; 3],
) {
    if w == 0 || h == 0 {
        return;
    }
    struct Lev {
        w: usize,
        h: usize,
        wt: Vec<f32>,
        col: Vec<[f32; 3]>,
    }
    let n = w * h;
    let mut wt = vec![0f32; n];
    let mut col = vec![[0f32; 3]; n];
    for i in 0..n {
        if valid[i] && !target[i] {
            wt[i] = 1.0;
            let c = px[i];
            col[i] = [c[0] as f32, c[1] as f32, c[2] as f32];
        }
    }
    let mut levs = vec![Lev { w, h, wt, col }];
    while levs.len() < 8 {
        let (lw, lh) = {
            let last = levs.last().unwrap();
            if last.w <= 4 || last.h <= 4 {
                break;
            }
            (last.w, last.h)
        };
        let nw = lw.div_ceil(2);
        let nh = lh.div_ceil(2);
        let mut nwt = vec![0f32; nw * nh];
        let mut ncol = vec![[0f32; 3]; nw * nh];
        {
            let last = levs.last().unwrap();
            for y in 0..lh {
                for x in 0..lw {
                    let i = y * lw + x;
                    let ww = last.wt[i];
                    if ww > 0.0 {
                        let di = (y / 2) * nw + (x / 2);
                        let c = last.col[i];
                        nwt[di] += ww;
                        ncol[di][0] += c[0] * ww;
                        ncol[di][1] += c[1] * ww;
                        ncol[di][2] += c[2] * ww;
                    }
                }
            }
        }
        for i in 0..nw * nh {
            let ww = nwt[i];
            if ww > 0.0 {
                ncol[i][0] /= ww;
                ncol[i][1] /= ww;
                ncol[i][2] /= ww;
            }
        }
        levs.push(Lev {
            w: nw,
            h: nh,
            wt: nwt,
            col: ncol,
        });
    }
    let last_idx = levs.len() - 1;
    let (cw, ch) = (levs[last_idx].w, levs[last_idx].h);
    let mut sum = [0f32; 3];
    let mut sw = 0f32;
    for i in 0..cw * ch {
        let ww = levs[last_idx].wt[i];
        if ww > 0.0 {
            let c = levs[last_idx].col[i];
            sum[0] += c[0] * ww;
            sum[1] += c[1] * ww;
            sum[2] += c[2] * ww;
            sw += ww;
        }
    }
    let avg = if sw > 0.0 {
        [sum[0] / sw, sum[1] / sw, sum[2] / sw]
    } else {
        [fallback[0] as f32, fallback[1] as f32, fallback[2] as f32]
    };
    let mut coarse = levs[last_idx].col.clone();
    for i in 0..cw * ch {
        if levs[last_idx].wt[i] <= 0.0 {
            coarse[i] = avg;
        }
    }
    relax_unknown(cw, ch, &levs[last_idx].wt, &mut coarse, 8);
    for lvl in (0..last_idx).rev() {
        let lw = levs[lvl].w;
        let lh = levs[lvl].h;
        let pw = levs[lvl + 1].w;
        let ph = levs[lvl + 1].h;
        let mut cur = vec![[0f32; 3]; lw * lh];
        for y in 0..lh {
            for x in 0..lw {
                let i = y * lw + x;
                if levs[lvl].wt[i] > 0.0 {
                    cur[i] = levs[lvl].col[i];
                } else {
                    let fx = ((x as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (pw as f32 - 1.0).max(0.0));
                    let fy = ((y as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (ph as f32 - 1.0).max(0.0));
                    let x0 = fx.floor() as usize;
                    let y0 = fy.floor() as usize;
                    let x1 = (x0 + 1).min(pw - 1);
                    let y1 = (y0 + 1).min(ph - 1);
                    let tx = fx - x0 as f32;
                    let ty = fy - y0 as f32;
                    let c00 = coarse[y0 * pw + x0];
                    let c10 = coarse[y0 * pw + x1];
                    let c01 = coarse[y1 * pw + x0];
                    let c11 = coarse[y1 * pw + x1];
                    for k in 0..3 {
                        let a = c00[k] * (1.0 - tx) + c10[k] * tx;
                        let b = c01[k] * (1.0 - tx) + c11[k] * tx;
                        cur[i][k] = a * (1.0 - ty) + b * ty;
                    }
                }
            }
        }
        let iters = if lvl == 0 { 12 } else { 6 };
        relax_unknown(lw, lh, &levs[lvl].wt, &mut cur, iters);
        coarse = cur;
    }
    for i in 0..n {
        if target[i] {
            let c = coarse[i];
            px[i] = [
                c[0].round().clamp(0.0, 255.0) as u8,
                c[1].round().clamp(0.0, 255.0) as u8,
                c[2].round().clamp(0.0, 255.0) as u8,
            ];
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn clean_fallback_rect(
    img: &mut RgbaImage,
    rgb: &[[u8; 3]],
    ddom: &[i32],
    dblur: &[i32],
    cw: usize,
    ch: usize,
    cx0: i32,
    cy0: i32,
    rx0: usize,
    ry0: usize,
    rx1: usize,
    ry1: usize,
    bg: [u8; 3],
) {
    let mut mask = vec![false; cw * ch];
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let i = y * cw + x;
            if ddom[i] > 34 || dblur[i] > 40 {
                mask[i] = true;
            }
        }
    }
    if !mask.iter().any(|&m| m) {
        return;
    }
    let (labels, infos) = label_blobs(&mask, cw, ch, true);
    let mut keep = vec![false; infos.len()];
    for l in 1..infos.len() {
        if infos[l].area >= 3 {
            keep[l] = true;
        }
    }
    for i in 0..cw * ch {
        mask[i] = labels[i] > 0 && keep[labels[i] as usize];
    }
    for _ in 0..2 {
        let prev = mask.clone();
        for y in ry0..ry1 {
            for x in rx0..rx1 {
                let i = y * cw + x;
                if prev[i] {
                    continue;
                }
                let mut near = false;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x as i32 + dx;
                        let ny = y as i32 + dy;
                        if nx < rx0 as i32
                            || ny < ry0 as i32
                            || nx >= rx1 as i32
                            || ny >= ry1 as i32
                        {
                            continue;
                        }
                        if prev[ny as usize * cw + nx as usize] {
                            near = true;
                            break;
                        }
                    }
                    if near {
                        break;
                    }
                }
                if near {
                    mask[i] = true;
                }
            }
        }
    }
    if !mask.iter().any(|&m| m) {
        return;
    }
    let mut valid = vec![false; cw * ch];
    let mut vcount = 0usize;
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let i = y * cw + x;
            if !mask[i] {
                valid[i] = true;
                vcount += 1;
            }
        }
    }
    if vcount < 8 {
        return;
    }
    let mut out = rgb.to_vec();
    pyramid_fill(&mut out, &valid, &mask, cw, ch, bg);
    for y in ry0..ry1 {
        for x in rx0..rx1 {
            let i = y * cw + x;
            if mask[i] {
                let c = out[i];
                *img.get_pixel_mut((cx0 + x as i32) as u32, (cy0 + y as i32) as u32) =
                    Rgba([c[0], c[1], c[2], 255]);
            }
        }
    }
}

/// High-precision lettering removal for one bubble/panel.
///
/// 1. Segment the bubble's own paper (background) component on the original page using a
///    strict foreground threshold, so gradient panels and bubble outlines stay intact.
/// 2. Keep only foreground blobs that are enclosed islands inside that paper (the lettering);
///    artwork outlines, dotted texture and neighbouring bubbles are excluded.
/// 3. Estimate the clean paper under the lettering's neighbourhood from the surrounding paper
///    pixels (pyramid fill) and add only pixels whose colour deviates from that estimate —
///    capturing anti-aliasing, soft glow and low-contrast strokes.
/// 4. Inpaint the mask with pyramid harmonic fill using ONLY paper colours from this bubble.
///
/// No rectangular fill patches, no flat squares, no colour bleeding from outside the bubble.
pub fn clean_bubble_lettering(
    img: &mut RgbaImage,
    orig: &RgbaImage,
    r: Rect,
    bg_hint: Option<[u8; 3]>,
) {
    let iw = orig.width() as i32;
    let ih = orig.height() as i32;
    let rx0 = (r.x as i32).clamp(0, iw);
    let ry0 = (r.y as i32).clamp(0, ih);
    let rx1 = ((r.x + r.w) as i32).clamp(0, iw);
    let ry1 = ((r.y + r.h) as i32).clamp(0, ih);
    if rx1 - rx0 < 4 || ry1 - ry0 < 4 {
        return;
    }
    let bg = bg_hint.unwrap_or_else(|| paper_background(orig, r));
    let dark_paper = luma(bg) <= 110.0;
    // Halo/glow/streak effects around lettering often extend well beyond the tight OCR
    // text box (e.g. comic "CHARGE!" speed streaks). Clean a generous paper-only ring
    // around the box so shadows/glow cannot survive as ghosts; the allowed-paper mask
    // still protects the bubble outline and everything outside the bubble.
    let halo: i32 = if dark_paper {
        ((r.h * 0.30).max(r.w * 0.06)).clamp(12.0, 48.0) as i32
    } else {
        (((r.h * 0.35).max(r.w * 0.10)).max(24.0)).clamp(12.0, 64.0) as i32
    };
    let ring_pad = 24i32;
    let pad = halo + ring_pad;
    let cx0 = (rx0 - pad).max(0);
    let cy0 = (ry0 - pad).max(0);
    let cx1 = (rx1 + pad).min(iw);
    let cy1 = (ry1 + pad).min(ih);
    let cw = (cx1 - cx0) as usize;
    let ch = (cy1 - cy0) as usize;
    if cw < 8 || ch < 8 {
        return;
    }
    let mut rgb = vec![[0u8; 3]; cw * ch];
    let mut crop = RgbaImage::new(cw as u32, ch as u32);
    for y in 0..ch {
        for x in 0..cw {
            let p = orig.get_pixel((cx0 + x as i32) as u32, (cy0 + y as i32) as u32);
            let c = [p[0], p[1], p[2]];
            rgb[y * cw + x] = c;
            crop.put_pixel(x as u32, y as u32, Rgba([c[0], c[1], c[2], 255]));
        }
    }
    let blurred = image::imageops::blur(&crop, 3.6);
    let rx0c = (rx0 - cx0) as usize;
    let ry0c = (ry0 - cy0) as usize;
    let rx1c = ((rx1 - cx0) as usize).min(cw);
    let ry1c = ((ry1 - cy0) as usize).min(ch);
    let rect_area = (rx1c.saturating_sub(rx0c) * ry1c.saturating_sub(ry0c)).max(1);
    let n = cw * ch;
    let mut ddom = vec![0i32; n];
    let mut dblur = vec![0i32; n];
    for y in 0..ch {
        for x in 0..cw {
            let i = y * cw + x;
            let c = rgb[i];
            let b = blurred.get_pixel(x as u32, y as u32);
            let dd = rgb_dist(c, bg);
            let db = (c[0] as i32 - b[0] as i32)
                .abs()
                .max((c[1] as i32 - b[1] as i32).abs())
                .max((c[2] as i32 - b[2] as i32).abs());
            ddom[i] = dd;
            dblur[i] = db;
        }
    }
    let neigh8 = [
        (-1i32, -1i32),
        (0, -1),
        (1, -1),
        (-1, 0),
        (1, 0),
        (-1, 1),
        (0, 1),
        (1, 1),
    ];
    // Adaptive glyph-core segmentation: pick the strictest threshold pass whose enclosed
    // glyph blobs cover a meaningful part of the text box. The strict pass keeps glowing
    // outlines and gradient panels separate; lower-contrast lettering falls back cleanly.
    let passes: [(i32, i32); 5] = [(200, 200), (160, 160), (130, 130), (100, 100), (75, 75)];
    let grow_radius = if dark_paper {
        halo.max(12) as u16
    } else {
        halo as u16
    };
    let margin = if dark_paper {
        grow_radius as usize
    } else {
        halo as usize
    };
    let ix0 = rx0c.saturating_sub(margin);
    let iy0 = ry0c.saturating_sub(margin);
    let ix1 = (rx1c + margin).min(cw);
    let iy1 = (ry1c + margin).min(ch);
    let mut in_region = vec![false; n];
    for y in iy0..iy1 {
        for x in ix0..ix1 {
            in_region[y * cw + x] = true;
        }
    }
    let mut core_union = vec![false; n];
    let mut base_labels: Option<Vec<u32>> = None;
    let mut base_allowed: Option<Vec<bool>> = None;
    let mut fallback_labels: Option<Vec<u32>> = None;
    let mut fallback_allowed: Option<Vec<bool>> = None;
    let mut fallback_cnt = 0usize;
    for &(dom_thr, blur_thr) in &passes {
        let fg: Vec<bool> = (0..n)
            .map(|i| ddom[i] > dom_thr || dblur[i] > blur_thr)
            .collect();
        let bgmask: Vec<bool> = fg.iter().map(|&f| !f).collect();
        let (bg_labels, bg_infos) = label_blobs(&bgmask, cw, ch, false);
        let mut counts = vec![0usize; bg_infos.len()];
        for y in ry0c..ry1c {
            for x in rx0c..rx1c {
                let l = bg_labels[y * cw + x] as usize;
                if l > 0 {
                    counts[l] += 1;
                }
            }
        }
        let mut paper = 0usize;
        let mut best = 0usize;
        for (l, &c) in counts.iter().enumerate().skip(1) {
            if c > best {
                best = c;
                paper = l;
            }
        }
        if paper == 0 || best * 100 < rect_area * 20 {
            continue;
        }
        let hole_limit = (n / 60).max(1500);
        let mut allowed_bg = vec![false; bg_infos.len()];
        allowed_bg[paper] = true;
        for l in 1..bg_infos.len() {
            if l != paper && !bg_infos[l].touches_border && bg_infos[l].area <= hole_limit {
                allowed_bg[l] = true;
            }
        }
        let (fg_labels, fg_infos) = label_blobs(&fg, cw, ch, true);
        let ncomp = fg_infos.len();
        let mut adj: Vec<Vec<u32>> = vec![Vec::new(); ncomp];
        for y in 1..ch.saturating_sub(1) {
            for x in 1..cw.saturating_sub(1) {
                let i = y * cw + x;
                let fl = fg_labels[i] as usize;
                if fl == 0 {
                    continue;
                }
                for &(dx, dy) in &neigh8 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                        continue;
                    }
                    let bl = bg_labels[ny as usize * cw + nx as usize];
                    if bl > 0 && !adj[fl].contains(&bl) {
                        adj[fl].push(bl);
                    }
                }
            }
        }
        let mut qual = vec![false; ncomp];
        let max_comp_area = (rect_area / 4).max(1500);
        for l in 1..ncomp {
            let info = &fg_infos[l];
            if info.touches_border || info.area < 2 || adj[l].is_empty() {
                continue;
            }
            if info.area > max_comp_area {
                continue;
            }
            if !adj[l].contains(&(paper as u32)) {
                continue;
            }
            let mut ok = true;
            for bl in &adj[l] {
                if !allowed_bg.get(*bl as usize).copied().unwrap_or(false) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            // skip long, ultra-thin decorative lines (artwork), keep glyphs and punctuation
            let bw = info.x1 - info.x0 + 1;
            let bh = info.y1 - info.y0 + 1;
            let density = info.area as f32 / (bw * bh).max(1) as f32;
            if info.area > 80 && density < 0.03 {
                continue;
            }
            qual[l] = true;
        }
        let mut cnt = 0usize;
        // Only glyphs inside the text box are lettering; dark arcs of the bubble outline that
        // cross the crop padding are artwork and must never enter the cleanup mask.
        for y in ry0c..ry1c {
            for x in rx0c..rx1c {
                let i = y * cw + x;
                let fl = fg_labels[i] as usize;
                if fl > 0 && qual[fl] {
                    core_union[i] = true;
                    cnt += 1;
                }
            }
        }
        if cnt < 2 {
            continue;
        }
        if base_labels.is_none() && cnt * 1000 >= rect_area * 80 {
            base_labels = Some(bg_labels.clone());
            base_allowed = Some(allowed_bg.clone());
        }
        if fallback_labels.is_none() || cnt > fallback_cnt {
            fallback_cnt = cnt;
            fallback_labels = Some(bg_labels.clone());
            fallback_allowed = Some(allowed_bg.clone());
        }
        // Once a pass isolates a qualifying glyph core there is no need to run the remaining
        // lower-threshold full-crop passes: for light paper bubbles the residual paper-deviation
        // pass erases every non-paper pixel in the whole cleanup zone regardless of the core
        // threshold; for dark/glowing bubbles wait until a solid core (>=8% of the text box) is
        // found so wide glow/shadow halos stay anchored correctly.
        if !dark_paper && fallback_labels.is_some() {
            break;
        }
        if base_labels.is_some() {
            break;
        }
    }
    let have_seg = (base_labels.is_some() && base_allowed.is_some())
        || (fallback_labels.is_some() && fallback_allowed.is_some());
    if !have_seg && dark_paper {
        clean_fallback_rect(
            img, &rgb, &ddom, &dblur, cw, ch, cx0, cy0, rx0c, ry0c, rx1c, ry1c, bg,
        );
        return;
    }
    let (bg_labels, allowed_bg) = if let (Some(l), Some(a)) = (base_labels, base_allowed) {
        (l, a)
    } else if let (Some(l), Some(a)) = (fallback_labels, fallback_allowed) {
        (l, a)
    } else {
        (vec![0u32; n], vec![false; 1])
    };
    let core = core_union;
    let raw_count = core.iter().filter(|&&c| c).count();
    if raw_count < 2 && dark_paper {
        clean_fallback_rect(
            img, &rgb, &ddom, &dblur, cw, ch, cx0, cy0, rx0c, ry0c, rx1c, ry1c, bg,
        );
        return;
    }
    let is_allowed = |i: usize| -> bool {
        let bl = bg_labels[i] as usize;
        bl > 0 && allowed_bg.get(bl).copied().unwrap_or(false)
    };
    let mut allowed_mask: Vec<bool> = (0..n).map(&is_allowed).collect();
    // True paper tone for dark/glowing bubbles: the mean of the darkest 12% of this
    // bubble's paper pixels. A plain median can be skewed bright by a large glow around the
    // lettering (turning clean black paper brown), which used to create visible fill patches.
    let mut fill_bg = bg;
    if dark_paper {
        let mut lum_pixels: Vec<(u8, [u8; 3])> = Vec::new();
        for i in 0..n {
            if is_allowed(i) && in_region[i] {
                let c = rgb[i];
                let yv = (c[0] as u32 * 77 + c[1] as u32 * 150 + c[2] as u32 * 29) >> 8;
                lum_pixels.push((yv as u8, c));
            }
        }
        if lum_pixels.len() >= 16 {
            lum_pixels.sort_by_key(|x| x.0);
            let take = (lum_pixels.len() * 12 / 100).max(8);
            let mut sum = [0u32; 3];
            for (_, c) in lum_pixels.iter().take(take) {
                sum[0] += c[0] as u32;
                sum[1] += c[1] as u32;
                sum[2] += c[2] as u32;
            }
            let d = |v: u32| (v / take as u32) as u8;
            fill_bg = [d(sum[0]), d(sum[1]), d(sum[2])];
        }
    }
    // Spatial distance from the core lettering (Chebyshev BFS over the whole crop, capped).
    let mut dist = vec![u16::MAX; n];
    let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for (i, &c) in core.iter().enumerate() {
        if c {
            dist[i] = 0;
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        let d = dist[i];
        if d >= grow_radius {
            continue;
        }
        let x = (i % cw) as i32;
        let y = (i / cw) as i32;
        for &(dx, dy) in &neigh8 {
            let nx = x + dx;
            let ny = y + dy;
            if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                continue;
            }
            let j = ny as usize * cw + nx as usize;
            if dist[j] == u16::MAX {
                dist[j] = d + 1;
                queue.push_back(j);
            }
        }
    }
    let mut target = core.clone();
    if dark_paper {
        // Dark/glowing bubbles, system panels and art boxes: estimate the clean paper near the
        // lettering from paper-coloured pixels farther away, then erase every contiguous
        // zone pixel that deviates from that estimate (lettering + soft glow).
        let mut zone = vec![false; n];
        for i in 0..n {
            if is_allowed(i) && in_region[i] && dist[i] <= grow_radius {
                zone[i] = true;
            }
        }
        let mut valid_est = vec![false; n];
        let mut est_count = 0usize;
        for i in 0..n {
            if is_allowed(i) && in_region[i] && !core[i] && !zone[i] {
                valid_est[i] = true;
                est_count += 1;
            }
        }
        if est_count < 8 {
            // tight bubble: use paper pixels around the glyph cores; the estimator ignores
            // core holes and keeps only this bubble's own paper colours
            valid_est.fill(false);
            for i in 0..n {
                if is_allowed(i) && in_region[i] && !core[i] {
                    valid_est[i] = true;
                }
            }
        }
        let mut est = rgb.clone();
        if est_count < 8 || est_count * 3 < zone.iter().filter(|&&z| z).count() {
            // Dense zone (lettering + glow fills almost the whole bubble): no trustworthy
            // outside paper ring — use the bubble's darkest paper tone directly.
            for i in 0..n {
                if zone[i] {
                    est[i] = fill_bg;
                }
            }
            const UNIFORM_RESIDUAL_T: i32 = 12;
            for i in 0..n {
                if zone[i] && !target[i] && rgb_dist(rgb[i], est[i]) > UNIFORM_RESIDUAL_T {
                    target[i] = true;
                }
            }
        } else {
            pyramid_fill(&mut est, &valid_est, &zone, cw, ch, fill_bg);
            const RESIDUAL_T: i32 = 10;
            for i in 0..n {
                if zone[i] && !target[i] && rgb_dist(rgb[i], est[i]) > RESIDUAL_T {
                    target[i] = true;
                }
            }
        }
    } else {
        // Light paper bubbles: build a leak-proof bubble-interior mask by flood-filling
        // paper-coloured pixels from the text box and filling enclosed holes (glyphs, shadows,
        // glow). Anything outside the bubble outline (background art, the outline itself) is
        // reachable from the crop border and therefore never cleaned. Inside the expanded
        // cleanup region (text box + halo) every interior pixel that deviates from the locally
        // estimated clean paper is erased, including soft drop shadows and speed streaks.
        // Adaptive paper tolerance: strict first (prevents lease from pale art / panel),
        // widen only when a tinted or gradient paper needs it to form a valid interior mask.
        let mut interior = vec![false; n];
        let mut have_interior = false;
        let mut leaked = false;
        for tol in [58i32, 90, 130, 175] {
            let mut paper_like = vec![false; n];
            for i in 0..n {
                paper_like[i] = rgb_dist(rgb[i], bg) <= tol;
            }
            let (pl_labels, pl_infos) = label_blobs(&paper_like, cw, ch, false);
            let mut selected = vec![false; pl_infos.len()];
            for y in ry0c..ry1c {
                for x in rx0c..rx1c {
                    let l = pl_labels[y * cw + x] as usize;
                    if l > 0 {
                        selected[l] = true;
                    }
                }
            }
            if !selected.iter().any(|&v| v) {
                for y in iy0..iy1 {
                    for x in ix0..ix1 {
                        let l = pl_labels[y * cw + x] as usize;
                        if l > 0 {
                            selected[l] = true;
                        }
                    }
                }
            }
            let mut seed = vec![false; n];
            for i in 0..n {
                let l = pl_labels[i] as usize;
                if l > 0 && selected[l] {
                    seed[i] = true;
                }
            }
            // Leak guard: an open bubble outline/tail can connect the interior paper to the page
            // background. A closed bubble interior stays inside the crop (or touches at most the
            // sides where the bubble meets the image edge); page-background leakage floods all
            // four crop borders and is implausibly large. Never erase pixels outside the bubble.
            let (mut t_top, mut t_bot, mut t_left, mut t_right) = (false, false, false, false);
            for (i, &is_seed) in seed.iter().enumerate() {
                if is_seed {
                    let x = i % cw;
                    let y = i / cw;
                    if y == 0 {
                        t_top = true;
                    }
                    if y + 1 == ch {
                        t_bot = true;
                    }
                    if x == 0 {
                        t_left = true;
                    }
                    if x + 1 == cw {
                        t_right = true;
                    }
                }
            }
            let seed_count = seed.iter().filter(|&&v| v).count();
            if (t_top && t_bot && t_left && t_right) || seed_count > rect_area.saturating_mul(16) {
                leaked = true;
                continue;
            }
            let mut reachable = vec![false; n];
            let mut q: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
            for x in 0..cw {
                for &y in &[0usize, ch - 1] {
                    let i = y * cw + x;
                    if !seed[i] && !reachable[i] {
                        reachable[i] = true;
                        q.push_back(i);
                    }
                }
            }
            for y in 0..ch {
                for &x in &[0usize, cw - 1] {
                    let i = y * cw + x;
                    if !seed[i] && !reachable[i] {
                        reachable[i] = true;
                        q.push_back(i);
                    }
                }
            }
            while let Some(i) = q.pop_front() {
                let x = (i % cw) as i32;
                let y = (i / cw) as i32;
                for &(dx, dy) in &[(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                        continue;
                    }
                    let j = ny as usize * cw + nx as usize;
                    if !seed[j] && !reachable[j] {
                        reachable[j] = true;
                        q.push_back(j);
                    }
                }
            }
            let mut cand = vec![false; n];
            let mut interior_in_rect = 0usize;
            for y in ry0c..ry1c {
                for x in rx0c..rx1c {
                    if !reachable[y * cw + x] {
                        interior_in_rect += 1;
                    }
                }
            }
            if interior_in_rect * 100 >= rect_area * 25 {
                for i in 0..n {
                    cand[i] = !reachable[i];
                }
                // Reject leaked/gigantic interiors; a genuine bubble interior is at most a few
                // times the text box area.
                let total = cand.iter().filter(|&&v| v).count();
                if total > rect_area.saturating_mul(16) {
                    leaked = true;
                    continue;
                }
                interior = cand;
                have_interior = true;
                break;
            }
        }
        if have_interior {
            allowed_mask = interior.clone();
        } else if leaked {
            // Open/leaky outline: safely clean only inside the text box without touching art or
            // background glyph-like details (cat drawings, speed lines, neighbouring speech).
            clean_fallback_rect(
                img, &rgb, &ddom, &dblur, cw, ch, cx0, cy0, rx0c, ry0c, rx1c, ry1c, bg,
            );
            return;
        } else {
            interior = allowed_mask.clone();
            let int_total = interior.iter().filter(|&&v| v).count();
            if int_total < 1 || int_total > rect_area.saturating_mul(16) {
                clean_fallback_rect(
                    img, &rgb, &ddom, &dblur, cw, ch, cx0, cy0, rx0c, ry0c, rx1c, ry1c, bg,
                );
                return;
            }
        }
        let mut zone = vec![false; n];
        for i in 0..n {
            if interior[i] && in_region[i] {
                zone[i] = true;
            }
        }
        let mut valid_est = vec![false; n];
        let mut est_count = 0usize;
        for i in 0..n {
            if interior[i] && !zone[i] {
                valid_est[i] = true;
                est_count += 1;
            }
        }
        let mut est = rgb.clone();
        if est_count < 8 {
            for i in 0..n {
                if zone[i] {
                    est[i] = bg;
                }
            }
        } else {
            pyramid_fill(&mut est, &valid_est, &zone, cw, ch, bg);
        }
        const LIGHT_RESIDUAL_T: i32 = 11;
        for i in 0..n {
            if zone[i] && !target[i] && rgb_dist(rgb[i], est[i]) > LIGHT_RESIDUAL_T {
                target[i] = true;
            }
        }
    }
    // Small 2px dilation inside the paper for the antialiased fringe.
    for _ in 0..2 {
        let prev = target.clone();
        for y in 0..ch {
            for x in 0..cw {
                let i = y * cw + x;
                if prev[i] || !allowed_mask[i] || !in_region[i] {
                    continue;
                }
                let mut near = false;
                for &(dx, dy) in &neigh8 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= cw as i32 || ny >= ch as i32 {
                        continue;
                    }
                    if prev[ny as usize * cw + nx as usize] {
                        near = true;
                        break;
                    }
                }
                if near {
                    target[i] = true;
                }
            }
        }
    }
    // Final inpaint: only paper pixels (inside this bubble) are valid colour sources.
    let mut valid = vec![false; n];
    let mut vcount = 0usize;
    for i in 0..n {
        if allowed_mask[i] && in_region[i] && !target[i] {
            valid[i] = true;
            vcount += 1;
        }
    }
    if vcount < 4 {
        for (i, &m) in target.iter().enumerate() {
            if m {
                let y = i / cw;
                let x = i % cw;
                *img.get_pixel_mut((cx0 + x as i32) as u32, (cy0 + y as i32) as u32) =
                    Rgba([fill_bg[0], fill_bg[1], fill_bg[2], 255]);
            }
        }
        return;
    }
    pyramid_fill(&mut rgb, &valid, &target, cw, ch, fill_bg);
    for y in 0..ch {
        for x in 0..cw {
            let i = y * cw + x;
            if target[i] {
                let c = rgb[i];
                *img.get_pixel_mut((cx0 + x as i32) as u32, (cy0 + y as i32) as u32) =
                    Rgba([c[0], c[1], c[2], 255]);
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
    let fill = [8u8, 12, 26, 255];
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

struct DrawPrep {
    bi: usize,
    rect: Rect,
    plate: bool,
    rot: f32,
    bg: [u8; 3],
    bg_light: bool,
    family: &'static str,
    weight: u16,
    line_factor: f32,
    color: [u8; 4],
    max_lines: usize,
    shadow: bool,
    ellipse: bool,
    text: String,
    pad_x: f32,
    pad_y: f32,
    inner: Rect,
    max_size: f32,
    outline: Option<[u8; 4]>,
    hscale: f32,
}

/// Typography profile chosen by the series story/genre (`[render] style_preset`).
#[derive(Clone, Copy)]
struct RenderProfile {
    body_family: &'static str,
    body_weight: u16,
    body_line_factor: f32,
    body_on_light: [u8; 4],
    body_on_dark: [u8; 4],
    body_shadow_on_light: bool,
    thought_weight: u16,
    thought_line_factor: f32,
    system_weight: u16,
    system_line_factor: f32,
    max_lines_normal: usize,
    busy_threshold: f32,
    outline_light: [u8; 4],
    outline_dark: [u8; 4],
    min_hscale: f32,
}

fn profile_for(cfg: &Config) -> RenderProfile {
    let preset = cfg.render.style_preset.trim().to_lowercase();
    let base = RenderProfile {
        body_family: FAMILY_NORMAL,
        body_weight: 700,
        body_line_factor: 1.45,
        body_on_light: [17, 17, 17, 255],
        body_on_dark: [244, 248, 255, 255],
        body_shadow_on_light: true,
        thought_weight: 400,
        thought_line_factor: 1.55,
        system_weight: 700,
        system_line_factor: 1.4,
        max_lines_normal: cfg.render.max_lines_normal.max(6),
        busy_threshold: 0.22,
        outline_light: [255, 255, 255, 210],
        outline_dark: [4, 6, 14, 235],
        min_hscale: cfg.render.min_hscale.clamp(0.78, 1.0),
    };
    match preset.as_str() {
        "manga" => RenderProfile {
            body_line_factor: 1.35,
            body_on_light: [12, 12, 16, 255],
            body_on_dark: [250, 250, 252, 255],
            thought_line_factor: 1.5,
            system_line_factor: 1.35,
            max_lines_normal: cfg.render.max_lines_normal.max(8),
            busy_threshold: 0.17,
            outline_light: [255, 255, 255, 225],
            outline_dark: [2, 4, 10, 240],
            ..base
        },
        "literary" | "classic" | "novel" => RenderProfile {
            body_weight: 400,
            body_line_factor: 1.56,
            body_on_light: [24, 24, 28, 255],
            body_on_dark: [245, 245, 248, 255],
            body_shadow_on_light: false,
            thought_weight: 400,
            thought_line_factor: 1.62,
            system_weight: 700,
            system_line_factor: 1.45,
            max_lines_normal: cfg.render.max_lines_normal.max(10),
            busy_threshold: 0.26,
            ..base
        },
        _ => base,
    }
}

/// Render all translated bubbles onto a page image.
///
/// Two-phase rendering: first every bubble's original lettering is erased on the untouched
/// page (precise glyph masks restricted to each bubble's own paper region), then all Persian
/// text/plates are drawn in a second pass. This guarantees cleaning can never wipe a
/// neighbour's translated text or blend two bubbles' backgrounds together.
pub fn render_page(
    mut img: RgbaImage,
    bubbles: &[Bubble],
    te: &mut TextEngine,
    cfg: &Config,
) -> Result<(RgbaImage, RenderStats)> {
    let prof = profile_for(cfg);
    let (w, h) = (img.width(), img.height());
    let orig = img.clone();
    let mut prep: Vec<DrawPrep> = Vec::new();
    for (bi, b) in bubbles.iter().enumerate() {
        if b.skip {
            continue;
        }
        let text = b.translation().trim().to_string();
        if text.is_empty() {
            continue;
        }
        let rect = clamp_rect(&b.bbox, w, h);
        let mut style = classify_bubble(b);
        if !cfg.render.colored_shouts && matches!(style, Style::Shout | Style::Profane) {
            style = Style::Normal;
        }
        let kind = b.effective_kind();
        let plate = matches!(style, Style::Sfx | Style::Thought | Style::Ending)
            || matches!(kind, "narration" | "sfx");
        let bg = paper_background(&orig, rect);
        let bg_light = luma(bg) > 128.0;
        let rot = if b.rotation.is_finite() {
            b.rotation.clamp(-45.0, 45.0)
        } else {
            0.0
        };
        let (family, weight, line_factor, color, mut max_lines, shadow) = if plate {
            match style {
                Style::Sfx => (FAMILY_DISPLAY, 400, 1.25, [224u8, 179, 255, 255], 3, false),
                Style::Ending => (FAMILY_NASTALIQ, 400, 2.0, [238u8, 244, 248, 255], 2, false),
                Style::Thought => (FAMILY_NORMAL, 400, 1.55, [216u8, 226, 232, 255], 6, false),
                _ => (FAMILY_NORMAL, 700, 1.45, [244u8, 248, 255, 255], 6, false),
            }
        } else {
            match style {
                Style::System => (
                    FAMILY_NORMAL,
                    prof.system_weight,
                    prof.system_line_factor,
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
                    6,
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
                    6,
                    false,
                ),
                Style::Thought => (
                    FAMILY_NORMAL,
                    prof.thought_weight,
                    prof.thought_line_factor,
                    if bg_light {
                        [69u8, 90, 100, 255]
                    } else {
                        [216u8, 226, 232, 255]
                    },
                    5,
                    false,
                ),
                _ => (
                    prof.body_family,
                    prof.body_weight,
                    prof.body_line_factor,
                    if bg_light {
                        prof.body_on_light
                    } else {
                        prof.body_on_dark
                    },
                    prof.max_lines_normal,
                    bg_light && prof.body_shadow_on_light,
                ),
            }
        };
        // Tall / narrow bubbles can carry more lines; this keeps type larger in irregular shapes
        // instead of shrinking to fit an arbitrary 6-line cap.
        if !plate && matches!(style, Style::Normal | Style::Thought) {
            let aspect = rect.h / rect.w.max(1.0);
            let extra = ((aspect - 0.8).max(0.0) * 4.0) as usize;
            max_lines = (max_lines + extra).min(18);
        }
        let ellipse = !plate
            && kind != "free"
            && matches!(style, Style::Normal | Style::Shout | Style::Profane);
        let pad_x = if ellipse {
            (rect.w * 0.055).max(3.0)
        } else {
            (rect.w * 0.035).max(2.0)
        };
        let pad_y = if ellipse {
            (rect.h * 0.055).max(3.0)
        } else {
            (rect.h * 0.03).max(2.0)
        };
        let inner = Rect {
            x: rect.x + pad_x,
            y: rect.y + pad_y,
            w: (rect.w - pad_x * 2.0).max(2.0),
            h: (rect.h - pad_y * 2.0).max(2.0),
        };
        let max_size = (rect.h * 0.55)
            .clamp(20.0, 96.0)
            .min(rect.w * 0.5)
            .max(18.0);
        // Optional slight horizontal condensing: if a narrow bubble must otherwise shrink the
        // text, condense horizontally (bounded) to keep the lettering readable and substantial.
        // Oval speech bubbles use ellipse fitting instead so text never crosses the outline.
        let mut hscale = 1.0f32;
        if cfg.render.auto_condense
            && !plate
            && !ellipse
            && rot.abs() < 2.0
            && text.chars().count() > 6
        {
            let hs = prof.min_hscale;
            if hs < 0.985 {
                let normal_fit = te.fit(
                    &text,
                    inner.w,
                    inner.h,
                    family,
                    weight,
                    max_size,
                    8.0,
                    line_factor,
                    max_lines,
                );
                let cond_fit = te.fit(
                    &text,
                    inner.w / hs,
                    inner.h,
                    family,
                    weight,
                    max_size,
                    8.0,
                    line_factor,
                    max_lines,
                );
                if cond_fit.fits && cond_fit.size >= normal_fit.size * 1.12 && cond_fit.size > 8.5 {
                    hscale = hs;
                }
            }
        }
        prep.push(DrawPrep {
            bi,
            rect,
            plate,
            rot,
            bg,
            bg_light,
            family,
            weight,
            line_factor,
            color,
            max_lines,
            shadow,
            ellipse,
            text,
            pad_x,
            pad_y,
            inner,
            max_size,
            outline: None,
            hscale,
        });
    }
    // Phase 1 — clean original lettering for every non-plate bubble on the untouched page.
    for p in &prep {
        if !p.plate {
            clean_bubble_lettering(&mut img, &orig, p.rect, Some(p.bg));
        }
    }
    // Phase 1b — contrast halos are decided from the cleaned page, before any new text exists.
    for p in prep.iter_mut() {
        if !p.plate && region_busy_with_bg(&img, p.rect, p.bg) > prof.busy_threshold {
            p.outline = Some(if p.bg_light {
                prof.outline_light
            } else {
                prof.outline_dark
            });
        }
    }
    // Phase 2 — draw plates and translated text. No cleanup happens here, so neighbouring
    // bubbles can never erase each other's text or overlap backgrounds.
    let mut drawn = 0usize;
    let mut min_font = 999.0f32;
    let mut overflow: Vec<usize> = Vec::new();
    for p in &prep {
        let t = p.text.as_str();
        if p.plate {
            // Opaque glass plate: fully hides the original art lettering underneath.
            if p.rot.abs() >= 2.0 {
                draw_plate_rotated(&mut img, p.rect, p.rect.w * 0.035 + 6.0, p.rot);
            } else {
                draw_plate(&mut img, p.rect, p.rect.w * 0.035 + 6.0);
            }
        }
        let (px, fits) = if p.rot.abs() >= 2.0 && p.rect.w >= 16.0 && p.rect.h >= 16.0 {
            let lw = p.rect.w.ceil() as u32;
            let lh = p.rect.h.ceil() as u32;
            let mut layer = RgbaImage::from_pixel(lw, lh, Rgba([0, 0, 0, 0]));
            let layer_rect = Rect {
                x: p.pad_x,
                y: p.pad_y,
                w: (lw as f32 - 2.0 * p.pad_x).max(4.0),
                h: (lh as f32 - 2.0 * p.pad_y).max(4.0),
            };
            let r = if p.ellipse {
                te.draw_fitted_ellipse(
                    &mut layer,
                    t,
                    layer_rect,
                    p.family,
                    p.weight,
                    p.color,
                    p.max_size,
                    8.0,
                    p.line_factor,
                    p.max_lines,
                    p.shadow,
                    p.outline,
                )
            } else {
                te.draw_fitted_checked(
                    &mut layer,
                    t,
                    layer_rect,
                    p.family,
                    p.weight,
                    p.color,
                    p.max_size,
                    8.0,
                    p.line_factor,
                    p.max_lines,
                    p.shadow,
                    p.outline,
                )
            };
            let rotated = rotate_layer(&layer, p.rot);
            blend_layer(
                &mut img,
                &rotated,
                p.rect.x.round() as i32,
                p.rect.y.round() as i32,
            );
            r
        } else if p.ellipse {
            te.draw_fitted_ellipse(
                &mut img,
                t,
                p.inner,
                p.family,
                p.weight,
                p.color,
                p.max_size,
                8.0,
                p.line_factor,
                p.max_lines,
                p.shadow,
                p.outline,
            )
        } else {
            te.draw_fitted_scaled(
                &mut img,
                t,
                p.inner,
                p.family,
                p.weight,
                p.color,
                p.max_size,
                8.0,
                p.line_factor,
                p.max_lines,
                p.shadow,
                p.outline,
                p.hscale,
            )
        };
        min_font = min_font.min(px);
        if !fits {
            overflow.push(p.bi);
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
    // optional channel / creator handles (only shown when the user configured them)
    let channel = b.channel.trim();
    let creator = b.creator.trim();
    let mut parts: Vec<String> = Vec::new();
    if !channel.is_empty() {
        parts.push(format!("کانال: \u{2066}{channel}\u{2069}"));
    }
    if !creator.is_empty() {
        parts.push(format!("سازنده: \u{2066}{creator}\u{2069}"));
    }
    if !parts.is_empty() {
        let line = parts.join("   •   ");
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
    }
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
    fn light_tinted_bubble_keeps_gradient_outside_glyphs() {
        // Blue artwork background, a large light bubble paper area with a subtle tint gradient,
        // and dark lettering. The bubble outline is not present, so the paper and background can
        // share a segmentation component (the exact case that used to cause rectangular fills).
        let mut img = RgbaImage::from_pixel(220, 160, Rgba([80, 120, 160, 255]));
        for y in 25..135 {
            for x in 25..195 {
                let tint = ((x as f32 - 25.0) / 170.0 * 26.0) as u8;
                *img.get_pixel_mut(x, y) = Rgba([218 - tint, 236 - tint / 3, 244, 255]);
            }
        }
        // bold lettering bars inside the text box
        for y in 62..74 {
            for x in 86..148 {
                *img.get_pixel_mut(x, y) = Rgba([12, 12, 16, 255]);
            }
        }
        for y in 82..94 {
            for x in 94..140 {
                *img.get_pixel_mut(x, y) = Rgba([12, 12, 16, 255]);
            }
        }
        let orig = img.clone();
        let r = Rect {
            x: 78.0,
            y: 58.0,
            w: 78.0,
            h: 40.0,
        };
        let bg = paper_background(&orig, r);
        assert!(luma(bg) > 180.0, "paper should be light: {bg:?}");
        clean_bubble_lettering(&mut img, &orig, r, Some(bg));
        // lettering interior is replaced by paper-like colour
        let p = img.get_pixel(110, 68);
        assert!(p[0] > 160 && p[1] > 160, "lettering must be erased: {p:?}");
        // distant paper pixels (tinted gradient) and blue outside artwork stay untouched
        let corner = img.get_pixel(45, 40);
        let oc = orig.get_pixel(45, 40);
        assert_eq!((corner[0], corner[1], corner[2]), (oc[0], oc[1], oc[2]));
        let outside = img.get_pixel(10, 10);
        assert_eq!((outside[0], outside[1], outside[2]), (80, 120, 160));
        // no wide rectangular patch: a paper pixel near the text box edge but outside glyphs
        // must keep its original tint
        let edge = img.get_pixel(80, 60);
        let oe = orig.get_pixel(80, 60);
        assert_eq!((edge[0], edge[1], edge[2]), (oe[0], oe[1], oe[2]));
    }

    #[test]
    fn light_bubble_cleans_wide_shadow_outside_text_box() {
        // white bubble with dark outline on a dark page, bold purple lettering + wide grey
        // speed-streak shadows extending far above/below the tight OCR text box.
        let mut img = RgbaImage::from_pixel(320, 200, Rgba([28, 24, 34, 255]));
        for y in 24..176 {
            for x in 24..296 {
                *img.get_pixel_mut(x, y) = Rgba([250, 250, 250, 255]);
            }
        }
        // bubble outline (must survive)
        for x in 24..296 {
            for &y in &[24u32, 25, 174, 175] {
                *img.get_pixel_mut(x, y) = Rgba([18, 18, 22, 255]);
            }
        }
        for y in 24..176 {
            for &x in &[24u32, 25, 294, 295] {
                *img.get_pixel_mut(x, y) = Rgba([18, 18, 22, 255]);
            }
        }
        // wide soft grey shadows (far outside the text box)
        for y in 52..76 {
            for x in 108..212 {
                if img.get_pixel(x, y)[0] > 200 {
                    *img.get_pixel_mut(x, y) = Rgba([214, 214, 216, 255]);
                }
            }
        }
        for y in 104..130 {
            for x in 108..212 {
                if img.get_pixel(x, y)[0] > 200 {
                    *img.get_pixel_mut(x, y) = Rgba([210, 208, 212, 255]);
                }
            }
        }
        // purple lettering (several glyph blocks) inside the tight box
        for y in 76..104 {
            for x in 100..220 {
                if (100..124).contains(&x) || (136..162).contains(&x) || (176..218).contains(&x) {
                    *img.get_pixel_mut(x, y) = Rgba([92, 24, 156, 255]);
                }
            }
        }
        let orig = img.clone();
        let r = Rect {
            x: 96.0,
            y: 72.0,
            w: 128.0,
            h: 36.0,
        };
        let bg = paper_background(&orig, r);
        assert!(luma(bg) > 200.0, "paper should be light: {bg:?}");
        clean_bubble_lettering(&mut img, &orig, r, Some(bg));
        let top = img.get_pixel(140, 58);
        let bot = img.get_pixel(140, 122);
        assert!(
            top[0] > 235 && top[1] > 235 && top[2] > 235,
            "top shadow must be erased, got {top:?}"
        );
        assert!(
            bot[0] > 235 && bot[1] > 235 && bot[2] > 235,
            "bottom shadow must be erased, got {bot:?}"
        );
        let core = img.get_pixel(190, 90);
        assert!(
            core[0] > 235 && core[1] > 235,
            "lettering core must be erased, got {core:?}"
        );
        // outline and outside page art untouched
        assert_eq!(img.get_pixel(24, 100)[0], 18);
        assert_eq!(img.get_pixel(295, 100)[0], 18);
        assert_eq!(img.get_pixel(10, 10)[0], 28);
        assert_eq!(img.get_pixel(10, 10)[2], 34);
    }

    #[test]
    fn light_bubble_without_glyph_core_uses_interior_residual() {
        // Low-contrast lettering (dist 55 from paper, below the strict glyph-core thresholds)
        // on a light bubble must still be erased through the paper-interior residual pass.
        let mut img = RgbaImage::from_pixel(220, 160, Rgba([28, 26, 34, 255]));
        for y in 24..136 {
            for x in 24..196 {
                *img.get_pixel_mut(x, y) = Rgba([240, 240, 240, 255]);
            }
        }
        for x in 24..196 {
            for &y in &[24u32, 25, 134, 135] {
                *img.get_pixel_mut(x, y) = Rgba([16, 16, 20, 255]);
            }
        }
        for y in 24..136 {
            for &x in &[24u32, 25, 194, 195] {
                *img.get_pixel_mut(x, y) = Rgba([16, 16, 20, 255]);
            }
        }
        for y in 62..98 {
            for x in 60..160 {
                if (60..92).contains(&x) || (100..126).contains(&x) || (136..160).contains(&x) {
                    *img.get_pixel_mut(x, y) = Rgba([185, 185, 185, 255]);
                }
            }
        }
        let orig = img.clone();
        let r = Rect {
            x: 52.0,
            y: 56.0,
            w: 114.0,
            h: 48.0,
        };
        let bg = paper_background(&orig, r);
        assert!(luma(bg) > 200.0);
        clean_bubble_lettering(&mut img, &orig, r, Some(bg));
        let mid = img.get_pixel(76, 80);
        assert!(
            mid[0] > 220 && mid[1] > 220 && mid[2] > 220,
            "low-contrast text must be erased, got {mid:?}"
        );
        assert_eq!(img.get_pixel(24, 80)[0], 16, "bubble outline must survive");
        assert_eq!(img.get_pixel(10, 10)[2], 34, "outside art must survive");
    }

    #[test]
    fn irregular_diamond_bubble_cleaned_without_outside_bleed() {
        // Diamond-shaped bubble (any-shape): interior mask must follow the shape, erase dark
        // lettering and a soft coloured shadow, keep the outline and dark outside untouched.
        let mut img = RgbaImage::from_pixel(240, 200, Rgba([22, 24, 30, 255]));
        let (cx, cy, rx, ry) = (120.0f32, 100.0f32, 92.0f32, 74.0f32);
        let inside = |x: f32, y: f32| ((x - cx).abs() / rx + (y - cy).abs() / ry) <= 1.0;
        for y in 0..200 {
            for x in 0..240 {
                if inside(x as f32, y as f32) {
                    *img.get_pixel_mut(x as u32, y as u32) = Rgba([246, 244, 250, 255]);
                }
            }
        }
        // outline ring near the diamond edge
        for y in 1..199 {
            for x in 1..239 {
                if inside(x as f32, y as f32)
                    && (!inside(x as f32 - 2.0, y as f32)
                        || !inside(x as f32 + 2.0, y as f32)
                        || !inside(x as f32, y as f32 - 2.0)
                        || !inside(x as f32, y as f32 + 2.0))
                {
                    *img.get_pixel_mut(x as u32, y as u32) = Rgba([18, 18, 24, 255]);
                }
            }
        }
        // soft coloured glow + bold purple text inside
        for y in 76..126 {
            for x in 72..168 {
                if inside(x as f32, y as f32) {
                    *img.get_pixel_mut(x as u32, y as u32) = Rgba([218, 196, 228, 255]);
                }
            }
        }
        for y in 88..112 {
            for x in 86..154 {
                *img.get_pixel_mut(x as u32, y as u32) = Rgba([86, 26, 148, 255]);
            }
        }
        let orig = img.clone();
        let r = Rect {
            x: 76.0,
            y: 80.0,
            w: 88.0,
            h: 40.0,
        };
        let bg = paper_background(&orig, r);
        clean_bubble_lettering(&mut img, &orig, r, Some(bg));
        let center = img.get_pixel(120, 100);
        assert!(
            center[0] > 230 && center[1] > 230 && center[2] > 230,
            "diamond interior must be cleaned, got {center:?}"
        );
        assert_eq!(
            img.get_pixel(5, 5)[0],
            22,
            "dark art outside bubble must stay intact"
        );
        // an outline pixel at the tip should remain dark
        let tip = img.get_pixel(30, 100);
        assert!(tip[0] < 80, "diamond outline must survive, got {tip:?}");
    }

    #[test]
    fn scaled_text_fits_and_stays_inside_rect() {
        let mut te = TextEngine::new();
        let mut img = RgbaImage::from_pixel(240, 80, Rgba([0, 0, 0, 0]));
        let rect = Rect {
            x: 20.0,
            y: 10.0,
            w: 170.0,
            h: 52.0,
        };
        let text = "این یک جمله‌ی آزمایشی برای بررسی فشردگی افقی است";
        let (s1, fits1) = te.draw_fitted_scaled(
            &mut img,
            text,
            rect,
            FAMILY_NORMAL,
            700,
            [20, 20, 20, 255],
            40.0,
            8.0,
            1.4,
            8,
            false,
            None,
            1.0,
        );
        assert!(fits1 && s1 >= 8.0);
        let mut img2 = RgbaImage::from_pixel(240, 80, Rgba([0, 0, 0, 0]));
        let (s2, fits2) = te.draw_fitted_scaled(
            &mut img2,
            text,
            rect,
            FAMILY_NORMAL,
            700,
            [20, 20, 20, 255],
            40.0,
            8.0,
            1.4,
            8,
            false,
            None,
            0.85,
        );
        assert!(fits2 && s2 >= 8.0);
        // condensed layout may use a larger font, and no drawn pixel leaves the rect bounds
        let mut outside = 0;
        for (x, y, p) in img2.enumerate_pixels() {
            if p[3] > 8
                && ((x as f32) < rect.x - 1.0
                    || (x as f32) > rect.x + rect.w + 1.0
                    || (y as f32) < rect.y - 1.0
                    || (y as f32) > rect.y + rect.h + 1.0)
            {
                outside += 1;
            }
        }
        assert_eq!(outside, 0, "scaled text must stay inside its rectangle");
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
