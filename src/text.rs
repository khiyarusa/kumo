//! Persian/Arabic shaping + rasterisation on RGBA images using cosmic-text (pure Rust).

use cosmic_text::{
    Attrs, Buffer, Color as CColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
};
use image::RgbaImage;

pub const FONT_VAZIR_REGULAR: &[u8] = include_bytes!("../assets/fonts/Vazirmatn-Regular.ttf");
pub const FONT_VAZIR_BOLD: &[u8] = include_bytes!("../assets/fonts/Vazirmatn-Bold.ttf");
pub const FONT_LALEZAR: &[u8] = include_bytes!("../assets/fonts/Lalezar-Regular.ttf");
pub const FONT_NASTALIQ: &[u8] = include_bytes!("../assets/fonts/NotoNastaliqUrdu.ttf");

pub const FAMILY_NORMAL: &str = "Vazirmatn";
pub const FAMILY_DISPLAY: &str = "Lalezar";
pub const FAMILY_NASTALIQ: &str = "Noto Nastaliq Urdu";

#[derive(Debug, Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub struct TextEngine {
    pub fs: FontSystem,
    pub cache: SwashCache,
}

fn blend_layer_rgba(dst: &mut RgbaImage, layer: &RgbaImage, ox: i32, oy: i32) {
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    for (sx, sy, px) in layer.enumerate_pixels() {
        let a = px[3] as f32 / 255.0;
        if a <= 0.001 {
            continue;
        }
        let x = ox + sx as i32;
        let y = oy + sy as i32;
        if x < 0 || y < 0 || x >= dw || y >= dh {
            continue;
        }
        let p = dst.get_pixel_mut(x as u32, y as u32);
        let da = p[3] as f32 / 255.0;
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.001 {
            continue;
        }
        let r = (px[0] as f32 * a + p[0] as f32 * da * (1.0 - a)) / out_a;
        let g = (px[1] as f32 * a + p[1] as f32 * da * (1.0 - a)) / out_a;
        let b = (px[2] as f32 * a + p[2] as f32 * da * (1.0 - a)) / out_a;
        *p = image::Rgba([
            r.round() as u8,
            g.round() as u8,
            b.round() as u8,
            (out_a * 255.0).round() as u8,
        ]);
    }
}

pub struct FitResult {
    pub size: f32,
    pub width: f32,
    /// Layout width used for wrapping (smaller than the box for ellipse fitting).
    pub layout_w: f32,
    /// false when even the minimum font size overflows the box (text would be clipped/too tall)
    pub fits: bool,
}

/// True when no line break splits a word in half (e.g. «بیمارستان» broken as «بیمارس / تان»).
fn layout_keeps_words(buffer: &Buffer, text: &str) -> bool {
    let mut parts: Vec<(usize, usize, usize)> = Vec::new();
    for (li, run) in buffer.layout_runs().enumerate() {
        for g in run.glyphs {
            if g.end > g.start {
                parts.push((g.start, g.end, li));
            }
        }
    }
    parts.sort_by_key(|p| (p.0, p.2));
    let bytes = text.as_bytes();
    let mut prev: Option<(usize, usize, usize)> = None;
    for (s, e, li) in parts {
        if let Some((_ps, pe, pl)) = prev {
            if li != pl && s >= pe {
                let a = pe.min(bytes.len());
                let b = s.min(bytes.len());
                if !bytes[a..b].iter().any(|c| (*c as char).is_whitespace()) {
                    return false;
                }
            }
            if s >= pe {
                prev = Some((s, e, li));
            }
        } else {
            prev = Some((s, e, li));
        }
    }
    true
}

impl TextEngine {
    pub fn new() -> Self {
        let mut fs = FontSystem::new();
        {
            let db = fs.db_mut();
            db.load_font_data(FONT_VAZIR_REGULAR.to_vec());
            db.load_font_data(FONT_VAZIR_BOLD.to_vec());
            db.load_font_data(FONT_LALEZAR.to_vec());
            db.load_font_data(FONT_NASTALIQ.to_vec());
        }
        Self {
            fs,
            cache: SwashCache::new(),
        }
    }

    fn make_buffer(
        &mut self,
        text: &str,
        width: f32,
        size: f32,
        family: &str,
        weight: u16,
        line_factor: f32,
    ) -> Buffer {
        let lh = size * line_factor;
        let mut buffer = Buffer::new(&mut self.fs, Metrics::new(size, lh));
        buffer.set_size(&mut self.fs, Some(width.max(8.0)), None);
        let fam = Family::Name(family);
        let attrs = Attrs::new().family(fam).weight(Weight(weight));
        buffer.set_text(&mut self.fs, text, attrs, Shaping::Advanced);
        buffer.shape_until_scroll(&mut self.fs, false);
        buffer
    }

    fn measure(buffer: &Buffer) -> (f32, f32) {
        let mut w: f32 = 0.0;
        let mut h: f32 = 0.0;
        let mut any = false;
        for run in buffer.layout_runs() {
            any = true;
            w = w.max(run.line_w);
            h = h.max(run.line_top + run.line_height);
        }
        if !any {
            h = 0.0;
        }
        (w, h)
    }

    /// Pick the largest font size in [min_size, max_size] that fits the box, and return metrics.
    #[allow(clippy::too_many_arguments)]
    pub fn fit(
        &mut self,
        text: &str,
        box_w: f32,
        box_h: f32,
        family: &str,
        weight: u16,
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
    ) -> FitResult {
        self.fit_inner(
            text,
            box_w,
            box_h,
            family,
            weight,
            max_size,
            min_size,
            line_factor,
            max_lines,
            false,
        )
    }

    /// Like [`fit`](Self::fit), but every laid-out line must also stay inside the ellipse
    /// inscribed in the box (speech bubbles are oval/cloud-shaped, so text touching the
    /// bounding-box corners would cross the bubble outline).
    #[allow(clippy::too_many_arguments)]
    pub fn fit_ellipse(
        &mut self,
        text: &str,
        box_w: f32,
        box_h: f32,
        family: &str,
        weight: u16,
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
    ) -> FitResult {
        self.fit_inner(
            text,
            box_w,
            box_h,
            family,
            weight,
            max_size,
            min_size,
            line_factor,
            max_lines,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn fit_inner(
        &mut self,
        text: &str,
        box_w: f32,
        box_h: f32,
        family: &str,
        weight: u16,
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
        ellipse: bool,
    ) -> FitResult {
        let w_avail = box_w.max(8.0);
        let h_avail = box_h.max(8.0);
        let lo_min = min_size.max(6.0);
        let rx = w_avail * 0.5;
        let ry = h_avail * 0.5;
        // For ovals, lines near the top/bottom must be shorter than lines in the middle. Try a
        // few wrapping widths so the text block can take an oval-friendly shape and keep the
        // largest font that still stays inside the ellipse.
        let widths: &[f32] = if ellipse {
            &[1.0, 0.88, 0.78, 0.68, 0.58]
        } else {
            &[1.0]
        };
        let mut best: Option<FitResult> = None;
        for &wf in widths {
            let lw = (w_avail * wf).max(8.0);
            let test = |this: &mut Self, size: f32| -> bool {
                let b = this.make_buffer(text, lw, size, family, weight, line_factor);
                let lines = b.layout_runs().count().max(1);
                let (w, h) = Self::measure(&b);
                if w > lw + 0.75 || h > h_avail + 0.5 || lines > max_lines.max(1) {
                    return false;
                }
                if !layout_keeps_words(&b, text) {
                    return false;
                }
                if ellipse {
                    let oy = (h_avail - h) * 0.5;
                    for run in b.layout_runs() {
                        let top = oy + run.line_top;
                        let bottom = top + run.line_height;
                        let dy = (top - ry).abs().max((bottom - ry).abs());
                        let nx = (run.line_w * 0.5) / rx;
                        let ny = dy / ry;
                        if nx * nx + ny * ny > 0.94 {
                            return false;
                        }
                    }
                }
                true
            };
            let mut lo = lo_min;
            let mut hi = max_size.max(lo);
            let ok0 = test(self, lo);
            if !ok0 {
                if best.is_none() {
                    let b = self.make_buffer(text, lw, lo, family, weight, line_factor);
                    let (w, _) = Self::measure(&b);
                    best = Some(FitResult {
                        size: lo,
                        width: w,
                        layout_w: lw,
                        fits: false,
                    });
                }
                continue;
            }
            let mut best_size = lo;
            for _ in 0..12 {
                let mid = (lo + hi) * 0.5;
                if test(self, mid) {
                    best_size = mid;
                    lo = mid;
                } else {
                    hi = mid;
                }
                if hi - lo < 0.5 {
                    break;
                }
            }
            let b = self.make_buffer(text, lw, best_size, family, weight, line_factor);
            let (w, _) = Self::measure(&b);
            let cand = FitResult {
                size: best_size,
                width: w,
                layout_w: lw,
                fits: true,
            };
            if best
                .as_ref()
                .map(|b| !b.fits || cand.size > b.size + 0.25)
                .unwrap_or(true)
            {
                best = Some(cand);
            }
        }
        best.unwrap_or(FitResult {
            size: lo_min,
            width: 0.0,
            layout_w: w_avail,
            fits: false,
        })
    }

    /// Draw centred text inside `rect`; returns the chosen font size and whether it fits at `min_size`.
    /// `outline` (optional colour) draws a thin halo around glyphs so text stays readable on busy art.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fitted_checked(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        rect: Rect,
        family: &str,
        weight: u16,
        color: [u8; 4],
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
        shadow: bool,
        outline: Option<[u8; 4]>,
    ) -> (f32, bool) {
        self.draw_fitted_checked_inner(
            img,
            text,
            rect,
            family,
            weight,
            color,
            max_size,
            min_size,
            line_factor,
            max_lines,
            shadow,
            outline,
            false,
        )
    }

    /// Like [`draw_fitted_checked`](Self::draw_fitted_checked) but fits text inside the ellipse
    /// inscribed in `rect` (speech bubbles), preventing glyphs from crossing the bubble outline.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fitted_ellipse(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        rect: Rect,
        family: &str,
        weight: u16,
        color: [u8; 4],
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
        shadow: bool,
        outline: Option<[u8; 4]>,
    ) -> (f32, bool) {
        self.draw_fitted_checked_inner(
            img,
            text,
            rect,
            family,
            weight,
            color,
            max_size,
            min_size,
            line_factor,
            max_lines,
            shadow,
            outline,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_fitted_checked_inner(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        rect: Rect,
        family: &str,
        weight: u16,
        color: [u8; 4],
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
        shadow: bool,
        outline: Option<[u8; 4]>,
        ellipse: bool,
    ) -> (f32, bool) {
        if text.trim().is_empty() {
            return (0.0, true);
        }
        let fit = if ellipse {
            self.fit_ellipse(
                text,
                rect.w,
                rect.h,
                family,
                weight,
                max_size,
                min_size,
                line_factor,
                max_lines,
            )
        } else {
            self.fit(
                text,
                rect.w,
                rect.h,
                family,
                weight,
                max_size,
                min_size,
                line_factor,
                max_lines,
            )
        };
        let layout_w = if ellipse { fit.layout_w } else { rect.w };
        let buffer = self.make_buffer(text, layout_w, fit.size, family, weight, line_factor);
        let (_tw, th) = Self::measure(&buffer);
        let ox = rect.x + (rect.w - layout_w) * 0.5;
        let oy = rect.y + (rect.h - th) / 2.0;
        if shadow {
            let sh = [0u8, 0, 0, (color[3] as f32 * 0.55) as u8];
            self.draw_buffer(img, &buffer, ox + 1.5, oy + 1.8, layout_w, sh);
        }
        if let Some(oc) = outline {
            let r = (fit.size * 0.055).clamp(1.2, 2.6);
            for (dx, dy) in [
                (-r, 0.0),
                (r, 0.0),
                (0.0, -r),
                (0.0, r),
                (-r * 0.72, -r * 0.72),
                (r * 0.72, -r * 0.72),
                (-r * 0.72, r * 0.72),
                (r * 0.72, r * 0.72),
            ] {
                self.draw_buffer(img, &buffer, ox + dx, oy + dy, layout_w, oc);
            }
        }
        self.draw_buffer(img, &buffer, ox, oy, layout_w, color);
        (fit.size, fit.fits)
    }

    /// Like `draw_fitted_checked`, but allows slight horizontal condensing (hscale < 1.0)
    /// to keep long text in narrow/irregular bubbles at a readable size. The text is laid out
    /// in a wider virtual column and then scaled horizontally onto the target rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fitted_scaled(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        rect: Rect,
        family: &str,
        weight: u16,
        color: [u8; 4],
        max_size: f32,
        min_size: f32,
        line_factor: f32,
        max_lines: usize,
        shadow: bool,
        outline: Option<[u8; 4]>,
        hscale: f32,
    ) -> (f32, bool) {
        if text.trim().is_empty() {
            return (0.0, true);
        }
        let hs = hscale.clamp(0.78, 1.02);
        if (hs - 1.0).abs() < 0.015 {
            return self.draw_fitted_checked(
                img,
                text,
                rect,
                family,
                weight,
                color,
                max_size,
                min_size,
                line_factor,
                max_lines,
                shadow,
                outline,
            );
        }
        let virtual_w = (rect.w / hs).max(8.0);
        let fit = self.fit(
            text,
            virtual_w,
            rect.h,
            family,
            weight,
            max_size,
            min_size,
            line_factor,
            max_lines,
        );
        let buffer = self.make_buffer(text, virtual_w, fit.size, family, weight, line_factor);
        let (_tw, th) = Self::measure(&buffer);
        let lw = virtual_w.ceil().max(8.0) as u32;
        let lh = rect.h.ceil().max(8.0) as u32;
        let mut layer = RgbaImage::from_pixel(lw, lh, image::Rgba([0, 0, 0, 0]));
        let oy = (rect.h - th) / 2.0;
        if shadow {
            let sh = [0u8, 0, 0, (color[3] as f32 * 0.55) as u8];
            self.draw_buffer(&mut layer, &buffer, 1.5, oy + 1.8, virtual_w, sh);
        }
        if let Some(oc) = outline {
            let r = (fit.size * 0.055).clamp(1.2, 2.6);
            for (dx, dy) in [
                (-r, 0.0),
                (r, 0.0),
                (0.0, -r),
                (0.0, r),
                (-r * 0.72, -r * 0.72),
                (r * 0.72, -r * 0.72),
                (-r * 0.72, r * 0.72),
                (r * 0.72, r * 0.72),
            ] {
                self.draw_buffer(&mut layer, &buffer, dx, oy + dy, virtual_w, oc);
            }
        }
        self.draw_buffer(&mut layer, &buffer, 0.0, oy, virtual_w, color);
        let target_w = rect.w.ceil().max(8.0) as u32;
        let scaled =
            image::imageops::resize(&layer, target_w, lh, image::imageops::FilterType::Triangle);
        blend_layer_rgba(img, &scaled, rect.x.round() as i32, rect.y.round() as i32);
        (fit.size, fit.fits)
    }

    /// Height needed to wrap `text` in a column of `width` at a fixed font size.
    pub fn measure_prose(
        &mut self,
        text: &str,
        width: f32,
        family: &str,
        weight: u16,
        size: f32,
        line_factor: f32,
    ) -> f32 {
        if text.trim().is_empty() {
            return 0.0;
        }
        let b = self.make_buffer(text, width, size, family, weight, line_factor);
        Self::measure(&b).1
    }

    /// Draw wrapped prose starting at `top` inside `[x, x + width]`, right-aligned for RTL text.
    /// Returns the height used. Used by the novel/light-novel typesetter.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_prose_at(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        x: f32,
        top: f32,
        width: f32,
        family: &str,
        weight: u16,
        color: [u8; 4],
        size: f32,
        line_factor: f32,
        align_right: bool,
    ) -> f32 {
        if text.trim().is_empty() {
            return 0.0;
        }
        let buffer = self.make_buffer(text, width, size, family, weight, line_factor);
        let (_w, th) = Self::measure(&buffer);
        let c = CColor::rgba(color[0], color[1], color[2], color[3]);
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        for run in buffer.layout_runs() {
            let free = (width - run.line_w).max(0.0);
            let line_dx = if align_right {
                if run.rtl {
                    0.0
                } else {
                    free
                }
            } else if run.rtl {
                -free
            } else {
                0.0
            };
            for glyph in run.glyphs.iter() {
                let pg = glyph.physical((0.0, 0.0), 1.0);
                let gx = x + line_dx + pg.x as f32;
                let gy = top + run.line_y + pg.y as f32;
                self.cache
                    .with_pixels(&mut self.fs, pg.cache_key, c, |dx, dy, px| {
                        let px_x = gx as i32 + dx;
                        let px_y = gy as i32 + dy;
                        if px_x >= 0 && px_y >= 0 && px_x < iw && px_y < ih {
                            let a = px.a() as f32 / 255.0;
                            if a <= 0.001 {
                                return;
                            }
                            let p = img.get_pixel_mut(px_x as u32, px_y as u32);
                            let sa = a * (color[3] as f32 / 255.0);
                            let da = p[3] as f32 / 255.0;
                            let out_a = sa + da * (1.0 - sa);
                            if out_a <= 0.001 {
                                return;
                            }
                            let r = (px.r() as f32 * sa + p[0] as f32 * da * (1.0 - sa)) / out_a;
                            let g = (px.g() as f32 * sa + p[1] as f32 * da * (1.0 - sa)) / out_a;
                            let b = (px.b() as f32 * sa + p[2] as f32 * da * (1.0 - sa)) / out_a;
                            *p = image::Rgba([
                                r.round() as u8,
                                g.round() as u8,
                                b.round() as u8,
                                (out_a * 255.0).round() as u8,
                            ]);
                        }
                    });
            }
        }
        th
    }

    /// Draw multi-line text centred horizontally at a known font size; returns total height.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_fixed(
        &mut self,
        img: &mut RgbaImage,
        text: &str,
        center_x: f32,
        top: f32,
        max_width: f32,
        family: &str,
        weight: u16,
        color: [u8; 4],
        size: f32,
        line_factor: f32,
    ) -> f32 {
        let buffer = self.make_buffer(text, max_width, size, family, weight, line_factor);
        let (_tw, th) = Self::measure(&buffer);
        let origin_x = center_x - max_width / 2.0;
        self.draw_buffer(img, &buffer, origin_x, top, max_width, color);
        th
    }

    fn draw_buffer(
        &mut self,
        img: &mut RgbaImage,
        buffer: &Buffer,
        ox: f32,
        oy: f32,
        box_w: f32,
        color: [u8; 4],
    ) {
        let c = CColor::rgba(color[0], color[1], color[2], color[3]);
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        for run in buffer.layout_runs() {
            let free = (box_w - run.line_w).max(0.0) * 0.5;
            let line_dx = if run.rtl { -free } else { free };
            for glyph in run.glyphs.iter() {
                let pg = glyph.physical((0.0, 0.0), 1.0);
                let gx = ox + line_dx + pg.x as f32;
                let gy = oy + run.line_y + pg.y as f32;
                self.cache
                    .with_pixels(&mut self.fs, pg.cache_key, c, |dx, dy, px| {
                        let x = gx as i32 + dx;
                        let y = gy as i32 + dy;
                        if x >= 0 && y >= 0 && x < iw && y < ih {
                            let a = px.a() as f32 / 255.0;
                            if a <= 0.001 {
                                return;
                            }
                            let p = img.get_pixel_mut(x as u32, y as u32);
                            let sa = a * (color[3] as f32 / 255.0);
                            let da = p[3] as f32 / 255.0;
                            let out_a = sa + da * (1.0 - sa);
                            if out_a <= 0.001 {
                                return;
                            }
                            let r = (px.r() as f32 * sa + p[0] as f32 * da * (1.0 - sa)) / out_a;
                            let g = (px.g() as f32 * sa + p[1] as f32 * da * (1.0 - sa)) / out_a;
                            let b = (px.b() as f32 * sa + p[2] as f32 * da * (1.0 - sa)) / out_a;
                            *p = image::Rgba([
                                r.round() as u8,
                                g.round() as u8,
                                b.round() as u8,
                                (out_a * 255.0).round() as u8,
                            ]);
                        }
                    });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shapes_persian_and_fits() {
        let mut te = TextEngine::new();
        let fit = te.fit(
            "سلام! به کومو خوش اومدی.",
            300.0,
            160.0,
            FAMILY_NORMAL,
            700,
            64.0,
            8.0,
            1.45,
            4,
        );
        assert!(fit.size >= 8.0 && fit.width > 10.0);
        let fit2 = te.fit(
            "به ما بپیوندید",
            400.0,
            200.0,
            FAMILY_NASTALIQ,
            400,
            100.0,
            10.0,
            1.95,
            2,
        );
        assert!(fit2.size >= 10.0);
    }

    #[test]
    fn ellipse_fit_keeps_lines_inside_bubble_outline() {
        let mut te = TextEngine::new();
        // Oval bubbles: every laid-out line's corners must stay inside the ellipse.
        for (text, w, h) in [
            ("صبح بخیر...", 160.0, 232.0),
            (
                "من به بچه‌های سال اول دبیرستان جوجوتسوی توکیو درس می‌دم.",
                102.0,
                129.0,
            ),
            ("ها؟", 50.0, 48.0),
        ] {
            let ell = te.fit_ellipse(text, w, h, FAMILY_NORMAL, 700, 86.5, 8.0, 1.35, 10);
            assert!(ell.fits, "should fit {text}");
            let b = te.make_buffer(text, ell.layout_w, ell.size, FAMILY_NORMAL, 700, 1.35);
            let (_tw, th) = TextEngine::measure(&b);
            let oy = (h - th) * 0.5;
            let rx = w * 0.5;
            let ry = h * 0.5;
            for run in b.layout_runs() {
                let top = oy + run.line_top;
                let bottom = top + run.line_height;
                let dy = (top - ry).abs().max((bottom - ry).abs());
                let nx = (run.line_w * 0.5) / rx;
                let ny = dy / ry;
                assert!(nx * nx + ny * ny <= 1.0, "line exits ellipse for {text}");
            }
        }
    }

    #[test]
    fn fit_never_splits_words_across_lines() {
        let mut te = TextEngine::new();
        for (text, w, h) in [
            ("باید بریم بیمارستان.", 111.0, 140.0),
            (
                "من به بچه‌های سال اول دبیرستان جوجوتسوی توکیو درس می‌دم.",
                104.0,
                131.0,
            ),
        ] {
            let fit = te.fit_ellipse(text, w, h, FAMILY_NORMAL, 700, 86.5, 8.0, 1.35, 10);
            assert!(fit.fits);
            let b = te.make_buffer(text, fit.layout_w, fit.size, FAMILY_NORMAL, 700, 1.35);
            assert!(
                layout_keeps_words(&b, text),
                "word split for {text} at size {}",
                fit.size
            );
        }
    }
}
