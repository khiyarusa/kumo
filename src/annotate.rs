//! Getting bubble annotations: sidecar JSON files or vision AI over page slices.

use anyhow::{bail, Context, Result};
use base64::Engine;
use image::{DynamicImage, RgbaImage};
use serde_json::json;
use std::path::{Path, PathBuf};

use crate::ai::{extract_json, msg_system, msg_user_vision, AiClient};
use crate::config::Config;
use crate::model::{parse_annotations, Bubble};

pub fn load_sidecar(image_path: &Path) -> Option<Vec<Bubble>> {
    let stem = image_path.file_stem()?.to_string_lossy().to_string();
    let dir = image_path.parent()?;
    for name in [
        format!("{stem}.json"),
        format!("{stem}.annotations.json"),
        format!("{stem}.kumo.json"),
    ] {
        let p = dir.join(&name);
        if p.exists() {
            if let Ok(txt) = std::fs::read_to_string(&p) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                    return Some(parse_annotations(&v));
                }
            }
        }
    }
    None
}

fn to_jpeg_data_url(img: &DynamicImage, max_side: u32, quality: u8) -> Result<String> {
    let (w, h) = (img.width(), img.height());
    let longest = w.max(h);
    let rgb = if longest > max_side {
        let s = max_side as f32 / longest as f32;
        let nw = ((w as f32 * s).round() as u32).max(1);
        let nh = ((h as f32 * s).round() as u32).max(1);
        img.resize_exact(nw, nh, image::imageops::FilterType::Lanczos3)
            .to_rgb8()
    } else {
        img.to_rgb8()
    };
    let mut buf = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    enc.encode(
        &rgb,
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .context("encoding slice JPEG")?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&buf);
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

fn vision_prompt() -> &'static str {
    r#"You are KUMO Vision, a professional manga/manhwa OCR and layout analyst.
Analyze this image slice and list every story text block that should be translated.
Return ONLY valid JSON (no markdown, no commentary):
{"bubbles":[{"type":"speech|narration|thought|system|shout|sfx","text":"original text","bbox":[x0,y0,x1,y1],"rotation":0}]}
Rules:
- bbox is [x0,y0,x1,y1] normalized 0..1000 on THIS image, an axis-aligned box around the interior text area where the translated text should be placed (inside the speech bubble / narration box / caption).
- rotation: optional tilt of the text/bubble in degrees, positive = clockwise, range -45..45 (e.g. 12 for a slightly tilted bubble; use 0 when the text is horizontal). Vertical Japanese text in a normal upright panel is 0.
- Read right-to-left manga panels and top-to-bottom webtoons carefully; list in natural reading order.
- one entry per bubble or text block; preserve line breaks with \n; never merge separate bubbles or speakers.
- type hints: speech = normal dialogue; shout = screaming/emphasized dialogue; thought = inner monologue or thought bubble; narration = captions/boxes/recap text; system = game/status window text; sfx = readable sound-effect lettering.
- include readable sound effects (as type sfx) even when stylized; skip only logos, scanlation credits, watermarks and page numbers.
- if a bubble is cut off at the top or bottom edge of the slice, skip it (another slice covers it).
- transcribe the original text exactly as written (keep character names, capitalization and punctuation); do not translate yet.
- if there is no text return {"bubbles":[]}."#
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let ix0 = a[0].max(b[0]);
    let iy0 = a[1].max(b[1]);
    let ix1 = a[2].min(b[2]);
    let iy1 = a[3].min(b[3]);
    let iw = (ix1 - ix0).max(0.0);
    let ih = (iy1 - iy0).max(0.0);
    let inter = iw * ih;
    let area_a = (a[2] - a[0]).max(1.0) * (a[3] - a[1]).max(1.0);
    let area_b = (b[2] - b[0]).max(1.0) * (b[3] - b[1]).max(1.0);
    inter / area_a.min(area_b).max(1.0)
}

/// Map slice-local 0..1000 boxes to full-page 0..1000 boxes and drop tiny fragments.
fn map_slice_bubbles(bubbles: Vec<Bubble>, y0: u32, slice_h: u32, page_h: u32) -> Vec<Bubble> {
    let sh = slice_h as f32;
    let ph = page_h.max(1) as f32;
    let mut out = Vec::new();
    for mut b in bubbles {
        if b.text.trim().is_empty() {
            continue;
        }
        let (bx0, bx1) = (b.bbox[0].clamp(0.0, 1000.0), b.bbox[2].clamp(0.0, 1000.0));
        let (by0, by1) = (b.bbox[1].clamp(0.0, 1000.0), b.bbox[3].clamp(0.0, 1000.0));
        if bx1 - bx0 < 8.0 || by1 - by0 < 6.0 {
            continue;
        }
        let full_y0 = (y0 as f32 + by0 / 1000.0 * sh) / ph * 1000.0;
        let full_y1 = (y0 as f32 + by1 / 1000.0 * sh) / ph * 1000.0;
        b.bbox = [
            bx0,
            full_y0.clamp(0.0, 1000.0),
            bx1,
            full_y1.clamp(0.0, 1000.0),
        ];
        out.push(b);
    }
    out
}

fn is_duplicate_bubble(out: &[Bubble], b: &Bubble) -> bool {
    out.iter().any(|o| {
        let same_text = o.text.trim().eq_ignore_ascii_case(b.text.trim());
        let ov = overlaps(&o.bbox, &b.bbox);
        let cx1 = (o.bbox[0] + o.bbox[2]) / 2.0;
        let cy1 = (o.bbox[1] + o.bbox[3]) / 2.0;
        let cx2 = (b.bbox[0] + b.bbox[2]) / 2.0;
        let cy2 = (b.bbox[1] + b.bbox[3]) / 2.0;
        let close = ((cx1 - cx2).powi(2) + (cy1 - cy2).powi(2)).sqrt() < 80.0;
        (same_text && (ov > 0.15 || close)) || ov > 0.72
    })
}

/// Analyse one logical slice (full-page coordinates returned). If the model keeps failing on a
/// tall slice, split it into two overlapping halves recursively instead of failing the chapter.
#[allow(clippy::too_many_arguments)]
fn analyze_slice(
    client: &AiClient,
    cfg: &Config,
    img: &DynamicImage,
    w: u32,
    y0: u32,
    y1: u32,
    label: &str,
    depth: u32,
    log: &dyn Fn(&str),
) -> Result<Vec<Bubble>> {
    let h = img.height();
    let slice = img.crop_imm(0, y0, w, y1 - y0);
    let data_url = to_jpeg_data_url(
        &DynamicImage::ImageRgba8(slice.to_rgba8()),
        cfg.ai.vision_max_side,
        88,
    )?;
    log(&format!("vision slice {label}: y={y0}..{y1}"));
    let mut msgs = vec![
        msg_system(vision_prompt()),
        msg_user_vision(
            &format!("Read this manga page slice (part {label}) and return the JSON."),
            &data_url,
        ),
    ];
    let mut bubbles: Vec<Bubble> = Vec::new();
    let mut last_err: Option<anyhow::Error> = None;
    let mut parsed_ok = false;
    for attempt in 0..3 {
        match client.chat(&msgs) {
            Ok(content) => match extract_json(&content) {
                Ok(v) if v.is_array() || v.get("bubbles").is_some() => {
                    bubbles = parse_annotations(&v);
                    parsed_ok = true;
                    break;
                }
                Ok(_) => {
                    last_err = Some(anyhow::anyhow!("vision reply JSON had no bubbles array"));
                    if attempt < 2 {
                        msgs.push(json!({"role": "assistant", "content": content}));
                        msgs.push(crate::ai::msg_user(
                            "That JSON was not in the required shape. Reply with ONLY {\"bubbles\":[...]} using the exact schema, no markdown or commentary.",
                        ));
                    }
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 2 {
                        msgs.push(json!({"role": "assistant", "content": content}));
                        msgs.push(crate::ai::msg_user(
                            "That reply was not valid JSON. Reply with ONLY the JSON object {\"bubbles\":[...]}, no markdown or commentary.",
                        ));
                    }
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    if parsed_ok {
        return Ok(map_slice_bubbles(bubbles, y0, y1 - y0, h));
    }
    if depth < 2 && y1 - y0 > 1400 {
        let mid = y0 + (y1 - y0) / 2;
        let ov = ((y1 - y0) / 8).clamp(40, 120);
        log(&format!(
            "vision slice {label} failed; splitting into two overlapping halves"
        ));
        let a = analyze_slice(
            client,
            cfg,
            img,
            w,
            y0,
            (mid + ov).min(y1),
            &format!("{label}a"),
            depth + 1,
            log,
        )?;
        let b = analyze_slice(
            client,
            cfg,
            img,
            w,
            mid.saturating_sub(ov),
            y1,
            &format!("{label}b"),
            depth + 1,
            log,
        )?;
        let mut merged = a;
        for x in b {
            if !is_duplicate_bubble(&merged, &x) {
                merged.push(x);
            }
        }
        return Ok(merged);
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("vision model returned no usable annotations")))
        .with_context(|| format!("vision slice {label} (y={y0}..{y1})"))
}

/// Run vision AI over a page (sliced when very tall), returning full-page normalized bubbles.
pub fn annotate_page_vision(path: &Path, cfg: &Config, log: &dyn Fn(&str)) -> Result<Vec<Bubble>> {
    let client = match AiClient::from_config(cfg, true) {
        Ok(c) => c,
        Err(e) if e.to_string().contains("VISION_MODEL_MISSING") => {
            bail!("VISION_MODEL_MISSING")
        }
        Err(e) => return Err(e),
    };
    let img = image::open(path).with_context(|| format!("opening image {}", path.display()))?;
    let (w, h) = (img.width(), img.height());
    let slice_h = ((w as f32 * 1.9).round() as u32).max(900).min(h.max(1));
    let overlap = 110u32.min(slice_h / 4);
    let mut out: Vec<Bubble> = Vec::new();
    let mut y0 = 0u32;
    let mut slice_no = 0;
    loop {
        let y1 = (y0 + slice_h).min(h);
        slice_no += 1;
        let slice_bubbles =
            analyze_slice(&client, cfg, &img, w, y0, y1, &slice_no.to_string(), 0, log)?;
        for b in slice_bubbles {
            if !is_duplicate_bubble(&out, &b) {
                out.push(b);
            }
        }
        if y1 >= h {
            break;
        }
        y0 = y1.saturating_sub(overlap);
    }
    for (i, b) in out.iter_mut().enumerate() {
        b.id = Some(i as u32);
    }
    Ok(out)
}

/// Render a tiny placeholder page image used by the offline demo.
pub fn demo_page_image() -> RgbaImage {
    let (w, h) = (760u32, 1320u32);
    let mut img = RgbaImage::from_pixel(w, h, image::Rgba([235, 239, 247, 255]));
    // simple comic panels
    let panels: [(u32, u32, u32, u32, [u8; 4]); 3] = [
        (28, 28, 732, 610, [28, 38, 68, 255]),
        (28, 640, 360, 1292, [64, 78, 122, 255]),
        (388, 640, 732, 1292, [122, 62, 86, 255]),
    ];
    for (x0, y0, x1, y1, col) in panels {
        for y in y0..y1 {
            for x in x0..x1 {
                if x < w && y < h {
                    img.put_pixel(x, y, image::Rgba(col));
                }
            }
        }
    }
    // white speech bubbles (rounded rectangles)
    draw_bubble(&mut img, 130.0, 130.0, 500.0, 170.0);
    draw_bubble(&mut img, 80.0, 760.0, 590.0, 210.0);
    draw_bubble(&mut img, 430.0, 1050.0, 290.0, 170.0);
    img
}

fn draw_bubble(img: &mut RgbaImage, x: f32, y: f32, w: f32, h: f32) {
    let (iw, ih) = (img.width() as i32, img.height() as i32);
    let x0 = x as i32;
    let y0 = y as i32;
    let x1 = (x + w) as i32;
    let y1 = (y + h) as i32;
    let rad = (h * 0.45).min(w * 0.25);
    let rad2 = rad * rad;
    for py in y0 - 4..=y1 + 4 {
        for px in x0 - 4..=x1 + 4 {
            if px < 0 || py < 0 || px >= iw || py >= ih {
                continue;
            }
            let dx = (px - x0) as f32;
            let dy = (py - y0) as f32;
            let cxd = if dx < rad {
                rad - dx
            } else if dx > w - rad {
                dx - (w - rad)
            } else {
                0.0
            };
            let cyd = if dy < rad {
                rad - dy
            } else if dy > h - rad {
                dy - (h - rad)
            } else {
                0.0
            };
            let d2 = cxd * cxd + cyd * cyd;
            if d2 <= rad2 {
                let p = img.get_pixel_mut(px as u32, py as u32);
                let edge = (rad2 - d2).sqrt();
                if edge < 4.0 {
                    *p = image::Rgba([18, 18, 24, 255]);
                } else {
                    *p = image::Rgba([255, 255, 255, 255]);
                }
            }
        }
    }
}

/// Approximate whether a file looks like a manga page image.
pub fn is_image_path(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "jfif" | "webp" | "gif" | "bmp" | "tif" | "tiff")
    )
}

pub fn annotations_to_json(bubbles: &[Bubble]) -> serde_json::Value {
    json!({"bubbles": bubbles})
}

pub fn cache_file(cache_dir: &Path, image_path: &Path) -> PathBuf {
    let stem = image_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "page".into());
    cache_dir.join(format!("{stem}.annotations.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slice_mapping_scales_and_drops_tiny() {
        let mk = |y0: f32, y1: f32, x1: f32| Bubble {
            id: None,
            text: "hi".into(),
            kind: "speech".into(),
            bbox: [10.0, y0, x1, y1],
            translated: None,
            skip: false,
            rotation: 0.0,
        };
        let mapped = map_slice_bubbles(
            vec![mk(500.0, 600.0, 500.0), mk(0.0, 3.0, 500.0)],
            1000,
            1000,
            2000,
        );
        assert_eq!(mapped.len(), 1);
        assert!((mapped[0].bbox[1] - 750.0).abs() < 0.01);
        assert!((mapped[0].bbox[3] - 800.0).abs() < 0.01);
        let dup_a = mk(100.0, 300.0, 600.0);
        let dup_b = mk(110.0, 310.0, 600.0);
        assert!(is_duplicate_bubble(&[dup_a], &dup_b));
    }
}
