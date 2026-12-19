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
    /// false when even the minimum font size overflows the box (text would be clipped/too tall)
    pub fits: bool,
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
        let w_avail = box_w.max(8.0);
        let h_avail = box_h.max(8.0);
        let test = |this: &mut Self, size: f32| -> (f32, f32, bool) {
            let b = this.make_buffer(text, w_avail, size, family, weight, line_factor);
            let lines = b.layout_runs().count().max(1);
            let (w, h) = Self::measure(&b);
            (
                w,
                h,
                w <= w_avail + 0.5 && h <= h_avail + 0.5 && lines <= max_lines.max(1),
            )
        };
        let mut lo = min_size.max(6.0);
        let mut hi = max_size.max(lo);
        let (w0, _h0, ok0) = test(self, lo);
        if !ok0 {
            return FitResult {
                size: lo,
                width: w0,
                fits: false,
            };
        }
        let mut best = lo;
        let mut best_ok = true;
        for _ in 0..12 {
            let mid = (lo + hi) * 0.5;
            let (_, _, ok) = test(self, mid);
            if ok {
                best = mid;
                best_ok = true;
                lo = mid;
            } else {
                hi = mid;
            }
            if hi - lo < 0.5 {
                break;
            }
        }
        let b = self.make_buffer(text, w_avail, best, family, weight, line_factor);
        let (w, _h) = Self::measure(&b);
        FitResult {
            size: best,
            width: w,
            fits: best_ok,
        }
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
        if text.trim().is_empty() {
            return (0.0, true);
        }
        let fit = self.fit(
            text,
            rect.w,
            rect.h,
            family,
            weight,
            max_size,
            min_size,
            line_factor,
            max_lines,
        );
        let buffer = self.make_buffer(text, rect.w, fit.size, family, weight, line_factor);
        let (_tw, th) = Self::measure(&buffer);
        let ox = rect.x;
        let oy = rect.y + (rect.h - th) / 2.0;
        if shadow {
            let sh = [0u8, 0, 0, (color[3] as f32 * 0.55) as u8];
            self.draw_buffer(img, &buffer, ox + 1.5, oy + 1.8, rect.w, sh);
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
                self.draw_buffer(img, &buffer, ox + dx, oy + dy, rect.w, oc);
            }
        }
        self.draw_buffer(img, &buffer, ox, oy, rect.w, color);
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
}
