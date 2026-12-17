//! End-to-end chapter pipeline: load pages → annotations → translation → styled render → PDF/CBZ.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::annotate::{
    annotate_page_vision, annotations_to_json, cache_file, demo_page_image, is_image_path,
    load_sidecar,
};
use crate::config::{ensure_dir, Config};
use crate::i18n::{tr, Lang};
use crate::model::{parse_annotations, Bubble};
use crate::pdf::{encode_jpeg, write_cbz, write_pdf, JpegPage};
use crate::render::{make_end_page, render_page};
use crate::text::TextEngine;
use crate::translate::mock_translate;

pub struct TranslateOptions {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub mock: bool,
    pub force: bool,
    pub no_end_page: bool,
    pub annotations_only: bool,
}

fn collect_pages(input: &Path, work: &Path, log: &dyn Fn(&str)) -> Result<Vec<PathBuf>> {
    if input.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(input)
            .with_context(|| format!("reading {}", input.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_image_path(p))
            .collect();
        files.sort_by_key(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        });
        return Ok(files);
    }
    let ext = input
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    if ext == "cbz" || ext == "zip" {
        let src_dir = work.join("_source");
        ensure_dir(&src_dir)?;
        let file =
            std::fs::File::open(input).with_context(|| format!("opening {}", input.display()))?;
        let mut archive = zip::ZipArchive::new(file).context("reading CBZ/ZIP archive")?;
        let mut files = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_string();
            if !is_image_path(Path::new(&name)) {
                continue;
            }
            let safe_name = Path::new(&name)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("page_{i:03}.png"));
            let out = src_dir.join(format!("{i:04}_{safe_name}"));
            let mut f = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut f)?;
            files.push(out);
        }
        files.sort_by_key(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        });
        log(&format!("extracted {} pages from archive", files.len()));
        return Ok(files);
    }
    if input.is_file() && is_image_path(input) {
        return Ok(vec![input.to_path_buf()]);
    }
    if !input.exists() {
        bail!("input not found: {}", input.display());
    }
    Ok(Vec::new())
}

fn default_output(input: &Path) -> PathBuf {
    let parent = input.parent().unwrap_or(Path::new(".")).to_path_buf();
    let stem = if input.is_dir() {
        input
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "chapter".into())
    } else {
        input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "chapter".into())
    };
    parent.join(format!("{stem}-kumo"))
}

fn write_json(path: &Path, v: &serde_json::Value) -> Result<()> {
    if let Some(p) = path.parent() {
        ensure_dir(p)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(v)?)?;
    Ok(())
}

/// Run the full translation pipeline.
pub fn run_translate(cfg: &Config, opts: TranslateOptions, lang: Lang) -> Result<()> {
    let log = |m: &str| println!("[kumo] {m}");
    let input = opts.input.clone();
    if !input.exists() {
        bail!(
            "{}: {}",
            tr(lang, "translate.input_missing"),
            input.display()
        );
    }
    let out_dir = opts
        .output
        .clone()
        .unwrap_or_else(|| default_output(&input));
    ensure_dir(&out_dir)?;
    let work = out_dir.clone();
    let pages = collect_pages(&input, &work, &log)?;
    if pages.is_empty() {
        bail!("{}", tr(lang, "translate.no_pages"));
    }
    log(&format!(
        "{}: {} {}",
        tr(lang, "translate.title"),
        pages.len(),
        tr(lang, "pipeline.pages")
    ));
    if opts.mock {
        log(tr(lang, "translate.mock"));
    }

    let mut te = TextEngine::new();
    let cache_dir = work.join("_cache").join("annotations");
    ensure_dir(&cache_dir)?;
    let pages_dir = work.join("pages");
    ensure_dir(&pages_dir)?;

    let mut jpeg_pages: Vec<(String, Vec<u8>)> = Vec::new();
    let mut pdf_pages: Vec<JpegPage> = Vec::new();
    let mut total_bubbles = 0usize;

    for (pi, page_path) in pages.iter().enumerate() {
        let stem = page_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("{:03}", pi + 1));
        let cache_path = cache_file(&cache_dir, page_path);
        let image_path = page_path.clone();
        // priority: cache (has translations) > sidecar JSON > vision AI ; --force ignores cache
        let mut bubbles: Vec<Bubble> = if !opts.force && cache_path.exists() {
            let txt = std::fs::read_to_string(&cache_path)?;
            let v: serde_json::Value = serde_json::from_str(&txt)?;
            parse_annotations(&v)
        } else {
            load_sidecar(&image_path).unwrap_or_default()
        };

        if bubbles.is_empty() {
            log(&format!(
                "{} {} ({}): {}",
                tr(lang, "translate.page"),
                pi + 1,
                stem,
                tr(lang, "translate.annotating")
            ));
            match annotate_page_vision(&image_path, cfg, &log) {
                Ok(b) => bubbles = b,
                Err(e) if e.to_string().contains("VISION_MODEL_MISSING") => {
                    bail!("{}", tr(lang, "pipeline.vision_no_model"))
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("vision annotation failed for {}", image_path.display())
                    })
                }
            }
        }
        if bubbles.is_empty() && !cache_path.exists() {
            write_json(&cache_path, &annotations_to_json(&bubbles))?;
        }
        if opts.annotations_only {
            write_json(&cache_path, &annotations_to_json(&bubbles))?;
            continue;
        }
        total_bubbles += bubbles.iter().filter(|b| !b.skip).count();
        let n_tr = crate::translate::translate_bubbles(&mut bubbles, cfg, opts.mock, &log)?;
        if n_tr > 0 {
            log(&format!("{}: {}", tr(lang, "translate.translating"), n_tr));
        }
        write_json(&cache_path, &annotations_to_json(&bubbles))?;

        let img = image::open(&image_path)
            .with_context(|| format!("opening {}", image_path.display()))?
            .to_rgba8();
        log(&format!(
            "{} {} / {} — {}",
            tr(lang, "translate.rendering"),
            pi + 1,
            pages.len(),
            stem
        ));
        let (rendered, stats) = render_page(img, &bubbles, &mut te, cfg)?;
        let jp = encode_jpeg(&rendered, cfg.render.quality)?;
        let fname = format!("{:03}_{}.jpg", pi + 1, stem);
        std::fs::write(pages_dir.join(&fname), &jp.jpeg)?;
        let _ = stats;
        pdf_pages.push(JpegPage {
            width: jp.width,
            height: jp.height,
            jpeg: jp.jpeg.clone(),
        });
        jpeg_pages.push((fname, jp.jpeg));
    }
    if opts.annotations_only {
        log(&format!(
            "{}: {}",
            tr(lang, "translate.finished"),
            cache_dir.display()
        ));
        return Ok(());
    }

    if cfg.render.end_page && !opts.no_end_page {
        let end = make_end_page(cfg, &mut te);
        let jp = encode_jpeg(&end, cfg.render.quality)?;
        let fname = "zzz_kumo_end.jpg".to_string();
        std::fs::write(pages_dir.join(&fname), &jp.jpeg)?;
        pdf_pages.push(JpegPage {
            width: jp.width,
            height: jp.height,
            jpeg: jp.jpeg.clone(),
        });
        jpeg_pages.push((fname, jp.jpeg));
    }

    let base = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .or_else(|| input.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "chapter".into());
    let base = if input.is_dir() {
        input
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(base)
    } else {
        base
    };
    let pdf_path = work.join(format!("{base}-fa.pdf"));
    let cbz_path = work.join(format!("{base}-fa.cbz"));
    log(&format!(
        "{} ({} {})…",
        tr(lang, "translate.packaging"),
        pages.len(),
        tr(lang, "pipeline.pages")
    ));
    write_pdf(&pdf_path, &pdf_pages, &format!("{base} — KUMO"))?;
    write_cbz(&cbz_path, &jpeg_pages)?;
    log(&format!(
        "{}: {} {} — {} {}",
        tr(lang, "translate.finished"),
        pages.len(),
        tr(lang, "pipeline.pages"),
        total_bubbles,
        tr(lang, "pipeline.bubbles")
    ));
    log(&format!(
        "{}: {}",
        tr(lang, "translate.outputs"),
        work.display()
    ));
    log(&format!("  PDF: {}", pdf_path.display()));
    log(&format!("  CBZ: {}", cbz_path.display()));
    log(&format!("  PNG/JPG pages: {}", pages_dir.display()));
    Ok(())
}

/// Generate and translate a demo page completely offline (no API needed).
pub fn run_demo(cfg: &Config, out: Option<PathBuf>, lang: Lang) -> Result<()> {
    let log = |m: &str| println!("[kumo] {m}");
    let out_dir = out.unwrap_or_else(|| {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("kumo-demo")
    });
    ensure_dir(&out_dir)?;
    let pages_dir = out_dir.join("pages");
    ensure_dir(&pages_dir)?;
    log(tr(lang, "demo.title"));
    let img = demo_page_image();
    let bubbles = vec![
        Bubble {
            id: Some(0),
            text: "Hello! Welcome to KUMO.".into(),
            kind: "speech".into(),
            bbox: [171.0, 98.0, 829.0, 227.0],
            translated: Some(mock_translate("Hello! Welcome to KUMO.", "fa")),
            skip: false,
        },
        Bubble {
            id: Some(1),
            text: "This page was rendered completely offline.".into(),
            kind: "speech".into(),
            bbox: [105.0, 576.0, 882.0, 735.0],
            translated: Some(mock_translate(
                "This page was rendered completely offline.",
                "fa",
            )),
            skip: false,
        },
        Bubble {
            id: Some(2),
            text: "Your turn!".into(),
            kind: "shout".into(),
            bbox: [566.0, 795.0, 947.0, 924.0],
            translated: Some(mock_translate("Your turn!", "fa")),
            skip: false,
        },
    ];
    let mut te = TextEngine::new();
    let (rendered, stats) = render_page(img, &bubbles, &mut te, cfg)?;
    let jp = encode_jpeg(&rendered, cfg.render.quality)?;
    let mut pdf_pages = vec![JpegPage {
        width: jp.width,
        height: jp.height,
        jpeg: jp.jpeg.clone(),
    }];
    let mut files = vec![("001_demo.jpg".to_string(), jp.jpeg.clone())];
    std::fs::write(pages_dir.join("001_demo.jpg"), &jp.jpeg)?;
    if cfg.render.end_page {
        let end = make_end_page(cfg, &mut te);
        let ep = encode_jpeg(&end, cfg.render.quality)?;
        std::fs::write(pages_dir.join("zzz_kumo_end.jpg"), &ep.jpeg)?;
        pdf_pages.push(JpegPage {
            width: ep.width,
            height: ep.height,
            jpeg: ep.jpeg.clone(),
        });
        files.push(("zzz_kumo_end.jpg".to_string(), ep.jpeg));
    }
    let pdf = out_dir.join("kumo-demo.pdf");
    let cbz = out_dir.join("kumo-demo.cbz");
    write_pdf(&pdf, &pdf_pages, "KUMO Demo")?;
    write_cbz(&cbz, &files)?;
    log(&format!(
        "{} {} bubble(s), min font {:.1}px",
        tr(lang, "common.done"),
        stats.bubbles,
        stats.min_font
    ));
    log(&format!(
        "{}: {}",
        tr(lang, "demo.output"),
        out_dir.display()
    ));
    println!("  PDF: {}", pdf.display());
    println!("  CBZ: {}", cbz.display());
    println!("  JPG: {}", pages_dir.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_demo_builds_pdf_and_cbz() {
        let cfg = Config::default();
        let dir = std::env::temp_dir().join(format!("kumo-demo-test-{}", std::process::id()));
        run_demo(&cfg, Some(dir.clone()), crate::i18n::Lang::En).unwrap();
        let pdf = std::fs::read(dir.join("kumo-demo.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(dir.join("kumo-demo.cbz").exists());
        assert!(dir.join("pages/001_demo.jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
