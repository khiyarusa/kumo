//! End-to-end chapter pipeline: load pages → annotations → translation → styled render → outputs.
//! Supports PDF / CBZ / per-page JPG / merged long-strip images, series batches and glossary text
//! collection. All logs go through an injectable sink so the MCP server and `--json` stay clean.

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::ai::AiClient;
use crate::annotate::{
    annotate_page_vision, annotations_to_json, cache_file, demo_page_image, is_image_path,
    load_sidecar,
};
use crate::config::{ensure_dir, Config};
use crate::glossary::{self, GlossaryFile};
use crate::i18n::{tr, Lang};
use crate::model::{parse_annotations, Bubble};
use crate::pdf::{encode_jpeg, write_cbz_refs, write_pdf_refs, ComicInfo, JpegPage};
use crate::render::{make_end_page, render_page};
use crate::text::TextEngine;
use crate::tm::{self, TranslationMemory};
use crate::translate::{mock_translate, shorten_bubbles, translate_bubbles};
use crate::util::{is_junk_file, natural_cmp, natural_sort_paths, write_atomic, write_atomic_str};

/// Maximum height of one long-strip image part (keeps memory bounded and below JPEG limits).
const LONG_STRIP_MAX_H: u32 = 40_000;

pub struct TranslateOptions {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub mock: bool,
    pub force: bool,
    pub no_end_page: bool,
    pub annotations_only: bool,
    /// Explicit glossary file (otherwise auto-discovered `glossary.toml`).
    pub glossary: Option<PathBuf>,
    /// Series name for report/TM provenance (auto-derived when empty).
    pub series: Option<String>,
    /// Output formats (pdf, cbz, pages, long); defaults to `[output].formats`.
    pub formats: Option<Vec<String>>,
    /// Print the final JSON report on stdout instead of human logs (logs go to stderr).
    pub json: bool,
    /// Quality mode override: fast | balanced | high | ultra (default: config style.quality).
    pub quality: Option<String>,
    /// Explicit story-bible.md (otherwise auto-discovered next to the chapter).
    pub bible: Option<PathBuf>,
    /// Translate bubbles and update the cache/report without rendering or packaging.
    pub translate_only: bool,
}

/// Per-chapter stats saved as `kumo-report.json` and appended to `~/.kumo/history.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub timestamp: String,
    pub chapter: String,
    pub series: String,
    pub target_language: String,
    pub pages: usize,
    pub bubbles: usize,
    pub translated: usize,
    pub tm_hits: usize,
    pub shortened: usize,
    pub min_font: f32,
    pub duration_secs: f64,
    pub glossary: String,
    pub pdf: String,
    pub cbz: String,
    #[serde(default)]
    pub formats: Vec<String>,
    #[serde(default)]
    pub long_images: Vec<String>,
    #[serde(default)]
    pub annotate_secs: f64,
    #[serde(default)]
    pub translate_secs: f64,
    #[serde(default)]
    pub render_secs: f64,
    #[serde(default)]
    pub package_secs: f64,
    #[serde(default)]
    pub quality_mode: String,
    #[serde(default)]
    pub qa_remaining: usize,
}

/// Normalise user/config format lists. Accepts commas/spaces and common aliases.
pub fn normalize_formats(input: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let push = |f: &str, out: &mut Vec<String>| {
        if !out.iter().any(|x| x == f) {
            out.push(f.to_string());
        }
    };
    for raw in input {
        for part in raw.split([',', ';', ' ']) {
            let p = part.trim().to_lowercase();
            if p.is_empty() {
                continue;
            }
            match p.as_str() {
                "pdf" => push("pdf", &mut out),
                "cbz" | "zip" => push("cbz", &mut out),
                "pages" | "jpg" | "jpeg" | "images" | "img" | "png" => push("pages", &mut out),
                "long" | "strip" | "longstrip" | "long-strip" | "webtoon" => push("long", &mut out),
                "all" => {
                    for f in ["pdf", "cbz", "pages", "long"] {
                        push(f, &mut out);
                    }
                }
                other => {
                    bail!("unknown output format '{other}' (supported: pdf, cbz, pages, long, all)")
                }
            }
        }
    }
    if out.is_empty() {
        bail!("no output formats selected (supported: pdf, cbz, pages, long, all)");
    }
    Ok(out)
}

fn collect_pages(input: &Path, work: &Path, log: &dyn Fn(&str)) -> Result<Vec<PathBuf>> {
    if input.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(input)
            .with_context(|| format!("reading {}", input.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file() && is_image_path(p) && !is_junk_file(p))
            .collect();
        natural_sort_paths(&mut files);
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
        // clear stale extraction so replaced archives don't mix pages
        if let Ok(rd) = std::fs::read_dir(&src_dir) {
            for e in rd.flatten() {
                if e.path().is_file() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let file =
            std::fs::File::open(input).with_context(|| format!("opening {}", input.display()))?;
        let mut archive = zip::ZipArchive::new(file).context("reading CBZ/ZIP archive")?;
        let mut entries: Vec<(String, usize)> = Vec::new();
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_string();
            let np = Path::new(&name);
            if !is_image_path(np) || is_junk_file(np) {
                continue;
            }
            entries.push((name, i));
        }
        // natural order of archive paths (page2 before page10)
        entries.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        let mut files = Vec::new();
        for (seq, (name, i)) in entries.into_iter().enumerate() {
            let mut entry = archive.by_index(i)?;
            let safe_name = Path::new(&name)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("page_{i:03}.png"));
            // zero-padded natural-order index keeps later natural sorts correct
            let out = src_dir.join(format!("{seq:05}_{safe_name}"));
            let mut f = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut f)?;
            files.push(out);
        }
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

pub fn default_output(input: &Path) -> PathBuf {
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
    let parent = if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent
    };
    parent.join(format!("{stem}-kumo"))
}

fn bible_file_display(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn chapter_base_name(input: &Path) -> String {
    if input.is_dir() {
        input
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "chapter".into())
    } else {
        input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .or_else(|| input.file_name().map(|s| s.to_string_lossy().to_string()))
            .unwrap_or_else(|| "chapter".into())
    }
}

fn write_json(path: &Path, v: &serde_json::Value) -> Result<()> {
    write_atomic_str(path, &serde_json::to_string_pretty(v)?)
}

fn append_history(rec: &RunRecord) {
    let path = Config::home_path("history.jsonl");
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Ok(line) = serde_json::to_string(rec) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Load all historical run records (newest last).
pub fn load_history() -> Vec<RunRecord> {
    let path = Config::home_path("history.jsonl");
    let Ok(txt) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    txt.lines()
        .filter_map(|l| serde_json::from_str::<RunRecord>(l.trim()).ok())
        .collect()
}

/// Remove stale KUMO-managed rendered page JPGs before writing a fresh set.
pub(crate) fn clear_old_pages(pages_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(pages_dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file()
            && matches!(
                p.extension()
                    .and_then(|x| x.to_str())
                    .map(|s| s.to_lowercase()),
                Some(ref s) if s == "jpg" || s == "jpeg"
            )
        {
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn encode_rgb_jpeg(rgb: &image::RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(40, 100));
    enc.encode(
        rgb.as_raw(),
        rgb.width(),
        rgb.height(),
        image::ExtendedColorType::Rgb8,
    )
    .context("encoding long-strip JPEG")?;
    Ok(out)
}

/// Merge rendered chapter pages vertically into tall webtoon strip image(s).
/// Pages of different widths are scaled to the widest page; strips taller than
/// `LONG_STRIP_MAX_H` are split into `-long-01.jpg`, `-long-02.jpg`, ... parts.
pub fn export_long_strip(
    pages: &[(String, JpegPage)],
    out_dir: &Path,
    base: &str,
    quality: u8,
) -> Result<Vec<PathBuf>> {
    if pages.is_empty() {
        return Ok(Vec::new());
    }
    let mut decoded: Vec<image::RgbImage> = Vec::with_capacity(pages.len());
    let mut target_w = 0u32;
    for (_, p) in pages {
        let im = image::load_from_memory(&p.jpeg)
            .context("decoding rendered page for long strip")?
            .to_rgb8();
        target_w = target_w.max(im.width());
        decoded.push(im);
    }
    let target_w = target_w.clamp(1, 4096);
    let row_bytes = target_w as usize * 3;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut cur_buf: Vec<u8> = Vec::new();
    let mut cur_h = 0u32;
    let flush = |buf: &mut Vec<u8>, h: &mut u32, parts: &mut Vec<Vec<u8>>| -> Result<()> {
        if *h == 0 {
            return Ok(());
        }
        let img = image::RgbImage::from_raw(target_w, *h, std::mem::take(buf))
            .ok_or_else(|| anyhow::anyhow!("long strip buffer size mismatch"))?;
        parts.push(encode_rgb_jpeg(&img, quality)?);
        *h = 0;
        Ok(())
    };
    for im in &decoded {
        let resized;
        let im_ref: &image::RgbImage = if im.width() != target_w {
            let nh =
                ((im.height() as f32 * target_w as f32 / im.width() as f32).round() as u32).max(1);
            resized =
                image::imageops::resize(im, target_w, nh, image::imageops::FilterType::CatmullRom);
            &resized
        } else {
            im
        };
        let mut row_start = 0u32;
        while row_start < im_ref.height() {
            let space = LONG_STRIP_MAX_H.saturating_sub(cur_h);
            if space == 0 {
                flush(&mut cur_buf, &mut cur_h, &mut parts)?;
                continue;
            }
            let take = (im_ref.height() - row_start).min(space);
            let start = row_start as usize * row_bytes;
            let end = (row_start + take) as usize * row_bytes;
            cur_buf.extend_from_slice(&im_ref.as_raw()[start..end]);
            cur_h += take;
            row_start += take;
            if cur_h >= LONG_STRIP_MAX_H {
                flush(&mut cur_buf, &mut cur_h, &mut parts)?;
            }
        }
    }
    flush(&mut cur_buf, &mut cur_h, &mut parts)?;
    let multi = parts.len() > 1;
    let mut paths = Vec::new();
    for (i, bytes) in parts.iter().enumerate() {
        let name = if multi {
            format!("{base}-fa-long-{:02}.jpg", i + 1)
        } else {
            format!("{base}-fa-long.jpg")
        };
        let p = out_dir.join(&name);
        write_atomic(&p, bytes)?;
        paths.push(p);
    }
    Ok(paths)
}

/// Split an extremely tall rendered page (> 65,000 px) into JPEG-safe segments.
fn split_rendered_page(rendered: image::RgbaImage) -> Vec<image::RgbaImage> {
    const MAX_H: u32 = 60_000;
    let (w, h) = (rendered.width(), rendered.height());
    if h <= 65_000 {
        return vec![rendered];
    }
    let mut out = Vec::new();
    let mut y = 0u32;
    while y < h {
        let take = (h - y).min(MAX_H);
        let crop = image::imageops::crop_imm(&rendered, 0, y, w, take).to_image();
        out.push(crop);
        y += take;
    }
    out
}

/// Core translation pipeline with an injectable log sink. Returns the run record (or `None` for
/// `--annotations-only`).
pub fn run_translate_with_log(
    cfg: &Config,
    opts: TranslateOptions,
    lang: Lang,
    log: &dyn Fn(&str),
) -> Result<Option<RunRecord>> {
    let started = Instant::now();
    let input = opts.input.clone();
    if !input.exists() {
        bail!(
            "{}: {}",
            tr(lang, "translate.input_missing"),
            input.display()
        );
    }
    let formats = normalize_formats(opts.formats.as_deref().unwrap_or(&cfg.output.formats))?;
    let write_pages = formats.iter().any(|f| f == "pages");
    let mut cfg_over = cfg.clone();
    if let Some(q) = &opts.quality {
        cfg_over.style.quality = q.clone();
    }
    let quality_mode = crate::translate::normalize_quality(&cfg_over.style.quality).to_string();
    let out_dir = opts
        .output
        .clone()
        .unwrap_or_else(|| default_output(&input));
    ensure_dir(&out_dir)?;
    let work = out_dir.clone();
    let pages = collect_pages(&input, &work, log)?;
    if pages.is_empty() {
        bail!(
            "{} (supported pages: jpg, jpeg, png, webp — hidden/._ files and __MACOSX are ignored)",
            tr(lang, "translate.no_pages")
        );
    }
    log(&format!(
        "{}: {} {} — formats: {}, quality: {}",
        tr(lang, "translate.title"),
        pages.len(),
        tr(lang, "pipeline.pages"),
        formats.join(", "),
        quality_mode
    ));
    if opts.mock {
        log(tr(lang, "translate.mock"));
    }

    // --- per-series glossary discovery & merge ---
    let mut cfg = cfg_over;
    let mut glossary_path_used = String::new();
    let mut glossary_series = String::new();
    if let Some(gp) = glossary::find_glossary(&input, Some(&out_dir), opts.glossary.as_deref()) {
        if !gp.is_file() {
            bail!("glossary file not found: {}", gp.display());
        }
        match GlossaryFile::load(&gp) {
            Ok(g) => {
                glossary_series = g.series.clone();
                glossary::merge_into_config(&mut cfg, &g);
                log(&format!(
                    "glossary: {} ({} terms) — {}",
                    gp.display(),
                    g.terms.len(),
                    if g.series.is_empty() {
                        "unnamed series"
                    } else {
                        g.series.as_str()
                    }
                ));
                glossary_path_used = gp.display().to_string();
            }
            Err(e) => return Err(e.context("loading series glossary")),
        }
    }
    // --- optional story bible (characters, voices, jokes, continuity) ---
    let mut bible = String::new();
    let mut bible_path_used = String::new();
    if let Some(bp) = glossary::find_bible(&input, Some(&out_dir), opts.bible.as_deref()) {
        if !bp.is_file() {
            bail!("story bible file not found: {}", bp.display());
        }
        let text = std::fs::read_to_string(&bp)
            .with_context(|| format!("reading story bible {}", bp.display()))?;
        if !text.trim().is_empty() {
            let chars = text.chars().count();
            bible = text.chars().take(12_000).collect();
            bible_path_used = bp.display().to_string();
            log(&format!("story bible: {} ({chars} chars)", bp.display()));
        }
    }
    let base = chapter_base_name(&input);
    let series = opts
        .series
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if glossary_series.trim().is_empty() {
                None
            } else {
                Some(glossary_series.clone())
            }
        })
        .unwrap_or_else(|| base.clone());

    // --- translation memory ---
    let mut tm = TranslationMemory::open_default();
    if !tm.is_empty() {
        log(&format!("translation memory loaded: {} entries", tm.len()));
    }

    let mut te = TextEngine::new();
    let cache_dir = work.join("_cache").join("annotations");
    ensure_dir(&cache_dir)?;
    let pages_dir = work.join("pages");
    if write_pages {
        ensure_dir(&pages_dir)?;
    }

    let mut chapter_pages: Vec<(String, JpegPage)> = Vec::new();
    let mut pages_cleared = false;
    let mut total_bubbles = 0usize;
    let mut total_translated = 0usize;
    let mut total_tm_hits = 0usize;
    let mut total_shortened = 0usize;
    let mut total_qa_remaining = 0usize;
    let mut min_font_overall = 999.0f32;
    let mut history: Vec<(String, String)> = Vec::new();

    // --- parallel vision prefetch for pages that have neither cache nor sidecar ---
    let prefetch_t0 = Instant::now();
    let prefetch_secs: f64;
    let mut prefetched: Vec<Option<std::result::Result<Vec<Bubble>, String>>> =
        (0..pages.len()).map(|_| None).collect();
    {
        let mut need: Vec<usize> = Vec::new();
        for (pi, page_path) in pages.iter().enumerate() {
            let cache_loaded = !opts.force && cache_file(&cache_dir, page_path).exists();
            let has_sidecar = if cache_loaded {
                false
            } else {
                load_sidecar(page_path).is_some()
            };
            if !cache_loaded && !has_sidecar {
                need.push(pi);
            }
        }
        if !need.is_empty() {
            if let Err(e) = AiClient::from_config(&cfg, true) {
                if e.to_string().contains("VISION_MODEL_MISSING") {
                    bail!("{}", tr(lang, "pipeline.vision_no_model"));
                }
                return Err(e);
            }
            let workers = (cfg.ai.vision_concurrency.clamp(1, 4) as usize).min(need.len());
            log(&format!(
                "annotating {} page(s) with vision AI ({} concurrent)…",
                need.len(),
                workers
            ));
            let queue: std::sync::Mutex<std::collections::VecDeque<usize>> =
                std::sync::Mutex::new(std::collections::VecDeque::from(need));
            type PrefetchItem = (usize, std::result::Result<Vec<Bubble>, String>, Vec<String>);
            let results: std::sync::Mutex<Vec<PrefetchItem>> = std::sync::Mutex::new(Vec::new());
            std::thread::scope(|scope| {
                for _ in 0..workers {
                    let queue = &queue;
                    let results = &results;
                    let cfg_ref = &cfg;
                    let pages_ref = &pages;
                    scope.spawn(move || loop {
                        let next = { queue.lock().unwrap().pop_front() };
                        let Some(pi) = next else { break };
                        let logs = std::cell::RefCell::new(Vec::<String>::new());
                        let r = annotate_page_vision(&pages_ref[pi], cfg_ref, &|m: &str| {
                            logs.borrow_mut().push(m.to_string())
                        })
                        .map_err(|e| format!("{e:#}"));
                        results.lock().unwrap().push((pi, r, logs.into_inner()));
                    });
                }
            });
            let mut res = results.into_inner().unwrap_or_default();
            res.sort_by_key(|(i, _, _)| *i);
            for (pi, r, logs) in res {
                for l in logs {
                    log(&l);
                }
                prefetched[pi] = Some(r);
            }
        }
        prefetch_secs = prefetch_t0.elapsed().as_secs_f64();
    }

    let mut annotate_secs = prefetch_secs;
    let mut translate_secs = 0.0f64;
    let mut render_secs = 0.0f64;
    let mut package_secs = 0.0f64;

    // --- phase 1: load annotations for every page (cache > sidecar > vision prefetch) ---
    let mut page_bubbles: Vec<Vec<Bubble>> = Vec::with_capacity(pages.len());
    for (pi, page_path) in pages.iter().enumerate() {
        let stem = page_path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("{:03}", pi + 1));
        let cache_path = cache_file(&cache_dir, page_path);
        let image_path = page_path.clone();
        // priority: cache (has translations) > sidecar JSON > vision AI ; --force ignores cache
        let cache_loaded = !opts.force && cache_path.exists();
        let sidecar = if cache_loaded {
            None
        } else {
            load_sidecar(&image_path)
        };
        let had_source = cache_loaded || sidecar.is_some();
        let mut bubbles: Vec<Bubble> = if cache_loaded {
            let txt = std::fs::read_to_string(&cache_path)?;
            let v: serde_json::Value = serde_json::from_str(&txt)?;
            parse_annotations(&v)
        } else {
            sidecar.unwrap_or_default()
        };

        if bubbles.is_empty() && !had_source {
            log(&format!(
                "{} {} ({}): {}",
                tr(lang, "translate.page"),
                pi + 1,
                stem,
                tr(lang, "translate.annotating")
            ));
            match prefetched[pi].take() {
                Some(Ok(b)) => bubbles = b,
                Some(Err(msg)) => {
                    return Err(anyhow::anyhow!(msg)).with_context(|| {
                        format!("vision annotation failed for {}", image_path.display())
                    })
                }
                None => {
                    let t0 = Instant::now();
                    let ann = annotate_page_vision(&image_path, &cfg, log);
                    annotate_secs += t0.elapsed().as_secs_f64();
                    match ann {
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
            }
        }
        if opts.annotations_only {
            write_json(&cache_path, &annotations_to_json(&bubbles))?;
            continue;
        }
        total_bubbles += bubbles.iter().filter(|b| !b.skip).count();
        page_bubbles.push(bubbles);
    }
    if opts.annotations_only {
        log(&format!(
            "{}: {}",
            tr(lang, "translate.finished"),
            cache_dir.display()
        ));
        return Ok(None);
    }

    // --- phase 2: translate the whole chapter as ONE cross-page batch ---
    // Previously each page was translated separately, repeating the system prompt / glossary /
    // story-bible and 5 ultra stages for every ~7-bubble page (60+ LLM calls per chapter).
    // Batching all pages into 60-bubble chunks keeps the same ultra quality (and gives the model
    // the full chapter context) while cutting LLM calls and prompt overhead by ~5-10x.
    {
        let mut flat: Vec<Bubble> = Vec::new();
        let mut bounds: Vec<(usize, usize)> = Vec::with_capacity(page_bubbles.len());
        for pb in &page_bubbles {
            let start = flat.len();
            flat.extend(pb.iter().cloned());
            bounds.push((start, flat.len()));
        }
        let mut n_tr = 0usize;
        let mut tm_hits = 0usize;
        if !flat.is_empty() {
            let t0 = Instant::now();
            let lookahead: Vec<String> = Vec::new();
            let (a, b) = {
                let mut ctxt = crate::translate::TranslateCtx {
                    mock: opts.mock,
                    history: &mut history,
                    tm: if opts.mock { None } else { Some(&mut tm) },
                    series: &series,
                    quality: &quality_mode,
                    bible: &bible,
                    lookahead: &lookahead,
                    log,
                };
                translate_bubbles(&mut flat, &cfg, &mut ctxt)?
            };
            n_tr = a;
            tm_hits = b;
            translate_secs += t0.elapsed().as_secs_f64();
        }
        if !opts.mock && !flat.is_empty() {
            let left = crate::qa::check_bubbles(&flat, &cfg).len();
            total_qa_remaining += left;
            if left > 0 {
                log(&format!("QA: {left} issue(s) left for manual review"));
            }
        }
        total_tm_hits += tm_hits;
        total_translated += n_tr;
        let ai_new = n_tr.saturating_sub(tm_hits);
        if ai_new > 0 {
            log(&format!(
                "{}: {}",
                tr(lang, "translate.translating"),
                ai_new
            ));
        }
        for (pi, page_path) in pages.iter().enumerate() {
            let (s, e) = bounds[pi];
            let pb: Vec<Bubble> = flat[s..e].to_vec();
            write_json(
                &cache_file(&cache_dir, page_path),
                &annotations_to_json(&pb),
            )?;
            page_bubbles[pi] = pb;
        }
        if !opts.mock {
            tm::save_best_effort(&mut tm);
        }
    }
    if opts.translate_only {
        tm::save_best_effort(&mut tm);
    }

    // --- phase 3: render every page from the translated bubbles (translate-only skips this) ---
    if !opts.translate_only {
        for (pi, page_path) in pages.iter().enumerate() {
            let stem = page_path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("{:03}", pi + 1));
            let cache_path = cache_file(&cache_dir, page_path);
            let image_path = page_path.clone();
            let mut bubbles = page_bubbles[pi].clone();
            log(&format!(
                "{} {} / {} — {}",
                tr(lang, "translate.rendering"),
                pi + 1,
                pages.len(),
                stem
            ));
            // Memory-friendly: never clone the RGBA page up-front. If an auto-shorten retry is
            // needed we reload the original from disk instead of keeping a second full-size image.
            let t0 = Instant::now();
            let mut stats;
            let mut rendered;
            {
                let original = image::open(&image_path)
                    .with_context(|| format!("opening {}", image_path.display()))?
                    .to_rgba8();
                let (img, st) = render_page(original, &bubbles, &mut te, &cfg)?;
                rendered = img;
                stats = st;
            }
            let mut shorten_round = 0u32;
            while !stats.overflow.is_empty()
                && !opts.mock
                && cfg.style.auto_shorten
                && shorten_round < 2
            {
                shorten_round += 1;
                log(&format!(
                    "{} bubble(s) overflow on page {} — asking AI for shorter phrasing (pass {})",
                    stats.overflow.len(),
                    pi + 1,
                    shorten_round
                ));
                match shorten_bubbles(&mut bubbles, &stats.overflow, &cfg, log) {
                    Ok(n) if n > 0 => {
                        total_shortened += n;
                        write_json(&cache_path, &annotations_to_json(&bubbles))?;
                        let original = image::open(&image_path)
                            .with_context(|| format!("re-opening {}", image_path.display()))?
                            .to_rgba8();
                        let refit = render_page(original, &bubbles, &mut te, &cfg)?;
                        rendered = refit.0;
                        stats = refit.1;
                    }
                    Ok(_) => break,
                    Err(e) => {
                        log(&format!("auto-shorten skipped: {e}"));
                        break;
                    }
                }
            }
            render_secs += t0.elapsed().as_secs_f64();
            if !stats.overflow.is_empty() && shorten_round > 0 {
                log(&format!(
                    "note: {} bubble(s) still tight after shortening",
                    stats.overflow.len()
                ));
            }
            if stats.bubbles > 0 {
                min_font_overall = min_font_overall.min(stats.min_font);
            }
            if write_pages && !pages_cleared {
                clear_old_pages(&pages_dir);
                pages_cleared = true;
            }
            let segments = split_rendered_page(rendered);
            let seg_count = segments.len();
            for (seg_i, seg) in segments.iter().enumerate() {
                let jp = encode_jpeg(seg, cfg.render.quality)?;
                let fname = if seg_count == 1 {
                    format!("{:03}_{}.jpg", pi + 1, stem)
                } else {
                    format!("{:03}_{}-{}.jpg", pi + 1, stem, seg_i + 1)
                };
                if write_pages {
                    write_atomic(&pages_dir.join(&fname), &jp.jpeg)?;
                }
                chapter_pages.push((fname, jp));
            }
            if seg_count > 1 {
                log(&format!(
                    "page {} was taller than JPEG limits and was split into {} sheets",
                    pi + 1,
                    seg_count
                ));
            }
            tm::save_best_effort(&mut tm);
        }
    }
    if opts.translate_only {
        tm::save_best_effort(&mut tm);
        let elapsed = started.elapsed().as_secs_f64();
        let record = RunRecord {
            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            chapter: base.clone(),
            series: series.clone(),
            target_language: cfg.target_language.clone(),
            pages: pages.len(),
            bubbles: total_bubbles,
            translated: total_translated.saturating_sub(total_tm_hits),
            tm_hits: total_tm_hits,
            shortened: 0,
            min_font: 0.0,
            duration_secs: (elapsed * 10.0).round() / 10.0,
            glossary: glossary_path_used,
            pdf: String::new(),
            cbz: String::new(),
            formats: Vec::new(),
            long_images: Vec::new(),
            annotate_secs: (annotate_secs * 100.0).round() / 100.0,
            translate_secs: (translate_secs * 100.0).round() / 100.0,
            render_secs: 0.0,
            package_secs: 0.0,
            quality_mode: quality_mode.clone(),
            qa_remaining: total_qa_remaining,
        };
        let _ = write_json(
            &work.join("kumo-report.json"),
            &serde_json::to_value(&record)?,
        );
        append_history(&record);
        log(&format!(
            "{}: {} {} — {} {} (translate-only, quality {}, QA left {})",
            tr(lang, "translate.finished"),
            pages.len(),
            tr(lang, "pipeline.pages"),
            total_bubbles,
            tr(lang, "pipeline.bubbles"),
            quality_mode,
            total_qa_remaining
        ));
        log(&format!(
            "{}: {}",
            tr(lang, "translate.outputs"),
            cache_dir.display()
        ));
        return Ok(Some(record));
    }

    let t_pkg = Instant::now();
    let mut end_page: Option<(String, JpegPage)> = None;
    if cfg.render.end_page && !opts.no_end_page {
        let end = make_end_page(&cfg, &mut te);
        let jp = encode_jpeg(&end, cfg.render.quality)?;
        let fname = "zzz_kumo_end.jpg".to_string();
        if write_pages {
            write_atomic(&pages_dir.join(&fname), &jp.jpeg)?;
        }
        end_page = Some((fname, jp));
    }

    log(&format!(
        "{} ({})…",
        tr(lang, "translate.packaging"),
        formats.join(", ")
    ));
    let pdf_path = work.join(format!("{base}-fa.pdf"));
    let cbz_path = work.join(format!("{base}-fa.cbz"));
    let mut pdf_done = String::new();
    let mut cbz_done = String::new();
    let mut long_images: Vec<String> = Vec::new();
    let total_out_pages = chapter_pages.len() + usize::from(end_page.is_some());

    if formats.iter().any(|f| f == "pdf") {
        let mut refs: Vec<&JpegPage> = chapter_pages.iter().map(|(_, p)| p).collect();
        if let Some((_, p)) = &end_page {
            refs.push(p);
        }
        write_pdf_refs(
            &pdf_path,
            &refs,
            &format!("{base} — KUMO"),
            cfg.render.max_width as f32,
        )?;
        pdf_done = pdf_path.display().to_string();
    }
    if formats.iter().any(|f| f == "cbz") {
        // borrow page buffers instead of cloning every JPEG into a second table
        let mut cbz_refs: Vec<(&str, &[u8])> = chapter_pages
            .iter()
            .map(|(n, p)| (n.as_str(), p.jpeg.as_slice()))
            .collect();
        if let Some((n, p)) = &end_page {
            cbz_refs.push((n.as_str(), p.jpeg.as_slice()));
        }
        let info = ComicInfo {
            title: base.clone(),
            series: series.clone(),
            number: extract_trailing_number(&base),
            language: cfg.target_language.clone(),
            writer: Some(cfg.branding.team_name.clone()),
            page_count: total_out_pages,
        };
        write_cbz_refs(&cbz_path, &cbz_refs, Some(&info))?;
        cbz_done = cbz_path.display().to_string();
    }
    if formats.iter().any(|f| f == "long") {
        // long-strip export intentionally excludes the credits/end page
        let longs = export_long_strip(&chapter_pages, &work, &base, cfg.render.quality)?;
        long_images = longs.iter().map(|p| p.display().to_string()).collect();
    }
    package_secs += t_pkg.elapsed().as_secs_f64();

    tm::save_best_effort(&mut tm);
    let elapsed = started.elapsed().as_secs_f64();
    let record = RunRecord {
        timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        chapter: base.clone(),
        series: series.clone(),
        target_language: cfg.target_language.clone(),
        pages: pages.len(),
        bubbles: total_bubbles,
        translated: total_translated.saturating_sub(total_tm_hits),
        tm_hits: total_tm_hits,
        shortened: total_shortened,
        min_font: if min_font_overall > 900.0 {
            0.0
        } else {
            min_font_overall
        },
        duration_secs: (elapsed * 10.0).round() / 10.0,
        glossary: glossary_path_used,
        pdf: pdf_done.clone(),
        cbz: cbz_done.clone(),
        formats,
        long_images: long_images.clone(),
        annotate_secs: (annotate_secs * 100.0).round() / 100.0,
        translate_secs: (translate_secs * 100.0).round() / 100.0,
        render_secs: (render_secs * 100.0).round() / 100.0,
        package_secs: (package_secs * 100.0).round() / 100.0,
        quality_mode: quality_mode.clone(),
        qa_remaining: total_qa_remaining,
    };
    let _ = write_json(
        &work.join("kumo-report.json"),
        &serde_json::to_value(&record)?,
    );
    append_history(&record);
    log(&format!(
        "{}: {} {} — {} {} ({} {:.1}s, min font {:.1}px, quality {}, QA left {}{})",
        tr(lang, "translate.finished"),
        pages.len(),
        tr(lang, "pipeline.pages"),
        total_bubbles,
        tr(lang, "pipeline.bubbles"),
        tr(lang, "common.done"),
        elapsed,
        record.min_font,
        quality_mode,
        total_qa_remaining,
        if bible_path_used.is_empty() {
            String::new()
        } else {
            format!(", bible {}", bible_file_display(&bible_path_used))
        }
    ));
    log(&format!(
        "{}: {}",
        tr(lang, "translate.outputs"),
        work.display()
    ));
    if !pdf_done.is_empty() {
        log(&format!("  PDF: {pdf_done}"));
    }
    if !cbz_done.is_empty() {
        log(&format!("  CBZ: {cbz_done}"));
    }
    if write_pages {
        log(&format!("  JPG pages: {}", pages_dir.display()));
    }
    for l in &long_images {
        log(&format!("  Long strip: {l}"));
    }
    Ok(Some(record))
}

/// Run the full translation pipeline with human-friendly logs (or JSON when `opts.json`).
pub fn run_translate(cfg: &Config, opts: TranslateOptions, lang: Lang) -> Result<()> {
    if opts.json {
        let log = |m: &str| eprintln!("[kumo] {m}");
        let rec = run_translate_with_log(cfg, opts, lang, &log)?;
        match rec {
            Some(r) => println!("{}", serde_json::to_string_pretty(&r)?),
            None => println!(
                "{}",
                serde_json::json!({"ok": true, "annotations_only": true})
            ),
        }
    } else {
        let log = |m: &str| println!("[kumo] {m}");
        run_translate_with_log(cfg, opts, lang, &log)?;
    }
    Ok(())
}

fn extract_trailing_number(base: &str) -> Option<String> {
    // find the last run of digits in the chapter name ("chapter-42", "ch 12.5" -> "12")
    let mut groups: Vec<&str> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in base.char_indices() {
        if c.is_ascii_digit() {
            if start.is_none() {
                start = Some(i);
            }
        } else if let Some(s) = start.take() {
            groups.push(&base[s..i]);
        }
    }
    if let Some(s) = start {
        groups.push(&base[s..]);
    }
    groups.last().map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Series batch translation
// ---------------------------------------------------------------------------

pub struct SeriesOptions {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub mock: bool,
    pub force: bool,
    pub no_end_page: bool,
    pub skip_existing: bool,
    pub glossary: Option<PathBuf>,
    pub formats: Option<Vec<String>>,
    pub json: bool,
    pub quality: Option<String>,
    pub bible: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChapterResult {
    pub name: String,
    /// done | skipped | failed
    pub status: String,
    pub output: String,
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SeriesSummary {
    pub series: String,
    pub output: String,
    pub total: usize,
    pub translated: usize,
    pub skipped: usize,
    pub failed: usize,
    pub chapters: Vec<ChapterResult>,
}

fn discover_chapters(root: &Path, out_root: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    let out_canon = out_root.canonicalize().ok();
    let mut chapter_dirs: Vec<PathBuf> = Vec::new();
    for e in walkdir::WalkDir::new(root)
        .max_depth(3)
        .into_iter()
        .flatten()
    {
        let p = e.path();
        if p == root {
            continue;
        }
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name.starts_with('_') {
            continue;
        }
        if let Some(oc) = &out_canon {
            if p.canonicalize().ok().as_ref() == Some(oc) {
                continue;
            }
        }
        let rel_check = p.strip_prefix(root).unwrap_or(p);
        if walkdir_ignored(rel_check) {
            continue;
        }
        let inside_chapter = chapter_dirs.iter().any(|c| p.starts_with(c));
        if inside_chapter {
            continue;
        }
        if e.file_type().is_file() {
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .map(|s| s.to_lowercase())
                .unwrap_or_default();
            if (ext == "cbz" || ext == "zip") && !is_junk_file(p) {
                let rel = p.strip_prefix(root).unwrap_or(p).with_extension("");
                let name = rel.to_string_lossy().replace(['/', '\\'], "-");
                found.push((name, p.to_path_buf()));
            }
        } else if e.file_type().is_dir() && dir_has_images(p) {
            // a folder that directly contains images is a chapter; skip everything nested inside it
            chapter_dirs.push(p.to_path_buf());
            let rel = p.strip_prefix(root).unwrap_or(p);
            let name = rel.to_string_lossy().replace(['/', '\\'], "-");
            found.push((name, p.to_path_buf()));
        }
    }
    found.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    found
}

/// Check a path relative to the series root; ancestor folder names (e.g. /home/user/tmp) are ignored.
fn walkdir_ignored(rel: &Path) -> bool {
    rel.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.starts_with('.')
            || matches!(
                s.as_ref(),
                "target" | "node_modules" | "_cache" | "_source" | "pages"
            )
            || s.ends_with("-kumo")
            || s.ends_with("-kumo-fa")
    })
}

fn dir_has_images(p: &Path) -> bool {
    std::fs::read_dir(p)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().is_file() && is_image_path(&e.path()) && !is_junk_file(&e.path()))
        })
        .unwrap_or(false)
}

/// Translate every chapter folder / CBZ found under `input` into `output` (default `<input>-kumo`).
pub fn run_series_with_log(
    cfg: &Config,
    opts: SeriesOptions,
    lang: Lang,
    log: &dyn Fn(&str),
) -> Result<SeriesSummary> {
    if !opts.input.is_dir() {
        bail!("series input must be a folder: {}", opts.input.display());
    }
    let root = opts.input.clone();
    let out_root = opts.output.clone().unwrap_or_else(|| {
        let parent = root.parent().unwrap_or(Path::new(".")).to_path_buf();
        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "series".into());
        parent.join(format!("{name}-kumo"))
    });
    ensure_dir(&out_root)?;
    let chapters = discover_chapters(&root, &out_root);
    if chapters.is_empty() {
        bail!(
            "no chapters found in {} (expected sub-folders of images or .cbz files)",
            root.display()
        );
    }
    if dir_has_images(&root) {
        log("note: images directly inside the root folder are ignored; use `kumo translate` for a single chapter");
    }
    let series_name = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "series".into());
    log(&format!(
        "series: {} — {} chapter(s) → {}",
        series_name,
        chapters.len(),
        out_root.display()
    ));
    let mut summary = SeriesSummary {
        series: series_name.clone(),
        output: out_root.display().to_string(),
        total: chapters.len(),
        ..Default::default()
    };
    for (idx, (name, path)) in chapters.iter().enumerate() {
        let out_dir = out_root.join(name);
        let base = chapter_base_name(path);
        if opts.skip_existing && out_dir.join(format!("{base}-fa.pdf")).is_file() {
            summary.skipped += 1;
            log(&format!(
                "[{}/{}] skip existing: {}",
                idx + 1,
                chapters.len(),
                name
            ));
            summary.chapters.push(ChapterResult {
                name: name.clone(),
                status: "skipped".into(),
                output: out_dir.display().to_string(),
                error: String::new(),
            });
            continue;
        }
        log(&format!(
            "[{}/{}] {} → {}",
            idx + 1,
            chapters.len(),
            name,
            out_dir.display()
        ));
        let chapter_opts = TranslateOptions {
            input: path.clone(),
            output: Some(out_dir.clone()),
            mock: opts.mock,
            force: opts.force,
            no_end_page: opts.no_end_page,
            annotations_only: false,
            glossary: opts.glossary.clone(),
            series: Some(series_name.clone()),
            formats: opts.formats.clone(),
            json: false,
            quality: opts.quality.clone(),
            bible: opts.bible.clone(),
            translate_only: false,
        };
        match run_translate_with_log(cfg, chapter_opts, lang, log) {
            Ok(_) => {
                summary.translated += 1;
                summary.chapters.push(ChapterResult {
                    name: name.clone(),
                    status: "done".into(),
                    output: out_dir.display().to_string(),
                    error: String::new(),
                });
            }
            Err(e) => {
                let msg = format!("{e:#}");
                log(&format!("chapter failed: {name}: {msg}"));
                summary.failed += 1;
                summary.chapters.push(ChapterResult {
                    name: name.clone(),
                    status: "failed".into(),
                    output: out_dir.display().to_string(),
                    error: msg,
                });
            }
        }
    }
    log(&format!(
        "series finished: {} translated, {} skipped, {} failed",
        summary.translated, summary.skipped, summary.failed
    ));
    Ok(summary)
}

/// CLI wrapper for series translation; logs to stdout or prints JSON when `opts.json`.
pub fn run_series(cfg: &Config, opts: SeriesOptions, lang: Lang) -> Result<()> {
    let json = opts.json;
    let summary = if json {
        let log = |m: &str| eprintln!("[kumo] {m}");
        run_series_with_log(cfg, opts, lang, &log)?
    } else {
        let log = |m: &str| println!("[kumo] {m}");
        run_series_with_log(cfg, opts, lang, &log)?
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    }
    if summary.failed > 0 {
        let names: Vec<String> = summary
            .chapters
            .iter()
            .filter(|c| c.status == "failed")
            .map(|c| c.name.clone())
            .collect();
        bail!("some chapters failed: {}", names.join(", "));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Glossary extraction helper
// ---------------------------------------------------------------------------

/// Gather bubble source texts from annotation caches / sidecars without calling the AI.
/// Useful before `kumo glossary extract`: run `kumo translate <chapter> --annotations-only` first.
pub fn collect_source_texts(input: &Path) -> Result<Vec<String>> {
    let mut texts: Vec<String> = Vec::new();
    fn push_from_value(texts: &mut Vec<String>, v: &serde_json::Value) {
        for b in parse_annotations(v) {
            let t = b.text.trim().to_string();
            if !t.is_empty() {
                texts.push(t);
            }
        }
    }
    let read_json = |p: &Path| -> Option<serde_json::Value> {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
    };
    if input.is_file() && is_image_path(input) {
        if let Some(bubbles) = load_sidecar(input) {
            texts.extend(bubbles.into_iter().map(|b| b.text));
        }
        if let Some(v) = input
            .parent()
            .map(|d| d.join("_cache").join("annotations"))
            .and_then(|d| read_json(&cache_file(&d, input)))
        {
            push_from_value(&mut texts, &v);
        }
        return Ok(texts);
    }
    if !input.is_dir() {
        bail!(
            "glossary extract expects a folder (or image) with annotation caches/sidecars: {}",
            input.display()
        );
    }
    // a chapter folder or a KUMO output folder both keep translations in _cache/annotations
    let cache_dirs: Vec<PathBuf> = vec![input.join("_cache").join("annotations")];
    for cache_dir in cache_dirs {
        if !cache_dir.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&cache_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
            .collect();
        files.sort();
        for f in files {
            if let Some(v) = read_json(&f) {
                push_from_value(&mut texts, &v);
            }
        }
    }
    // sidecars (or sidecar-only chapter provided by the user)
    let mut entries: Vec<PathBuf> = std::fs::read_dir(input)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_image_path(p) && !is_junk_file(p))
        .collect();
    entries.sort();
    for img in entries {
        if let Some(bubbles) = load_sidecar(&img) {
            texts.extend(bubbles.into_iter().map(|b| b.text));
        }
    }
    texts.sort();
    texts.dedup();
    Ok(texts)
}

// ---------------------------------------------------------------------------
// Offline demo
// ---------------------------------------------------------------------------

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
            rotation: 0.0,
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
            rotation: 0.0,
        },
        Bubble {
            id: Some(2),
            text: "Your turn!".into(),
            kind: "shout".into(),
            bbox: [566.0, 795.0, 947.0, 924.0],
            translated: Some(mock_translate("Your turn!", "fa")),
            skip: false,
            rotation: 0.0,
        },
    ];
    let mut te = TextEngine::new();
    let (rendered, stats) = render_page(img, &bubbles, &mut te, cfg)?;
    let jp = encode_jpeg(&rendered, cfg.render.quality)?;
    let mut files: Vec<(String, JpegPage)> = vec![("001_demo.jpg".to_string(), jp)];
    if cfg.render.end_page {
        let end = make_end_page(cfg, &mut te);
        let ep = encode_jpeg(&end, cfg.render.quality)?;
        files.push(("zzz_kumo_end.jpg".to_string(), ep));
    }
    for (name, page) in &files {
        write_atomic(&pages_dir.join(name), &page.jpeg)?;
    }
    let pdf = out_dir.join("kumo-demo.pdf");
    let cbz = out_dir.join("kumo-demo.cbz");
    let refs: Vec<&JpegPage> = files.iter().map(|(_, p)| p).collect();
    write_pdf_refs(&pdf, &refs, "KUMO Demo", cfg.render.max_width as f32)?;
    let info = ComicInfo {
        title: "KUMO Demo".into(),
        series: "KUMO".into(),
        number: None,
        language: cfg.target_language.clone(),
        writer: Some(cfg.branding.team_name.clone()),
        page_count: files.len(),
    };
    let demo_refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, p)| (n.as_str(), p.jpeg.as_slice()))
        .collect();
    write_cbz_refs(&cbz, &demo_refs, Some(&info))?;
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
    #[test]
    fn chapter_number_extraction() {
        assert_eq!(extract_trailing_number("chapter-42").as_deref(), Some("42"));
        assert_eq!(extract_trailing_number("Solo 12.5").as_deref(), Some("5"));
        assert_eq!(extract_trailing_number("prologue"), None);
    }
    #[test]
    fn non_ascii_page_names_and_default_output() {
        let p = Path::new("/tmp/series/chapter 12.cbz");
        assert_eq!(
            default_output(p),
            PathBuf::from("/tmp/series/chapter 12-kumo")
        );
        let d = Path::new("/tmp/series/ch 3");
        assert_eq!(default_output(d), PathBuf::from("/tmp/series/ch 3-kumo"));
    }
    #[test]
    fn formats_normalisation() {
        let f = normalize_formats(&["pdf,long".into(), "JPG".into()]).unwrap();
        assert_eq!(f, vec!["pdf", "long", "pages"]);
        assert_eq!(
            normalize_formats(&["all".into()]).unwrap(),
            vec!["pdf", "cbz", "pages", "long"]
        );
        let f2 = normalize_formats(&["pdf".into(), "pdf".into()]).unwrap();
        assert_eq!(f2, vec!["pdf"]);
        assert!(normalize_formats(&["epub".into()]).is_err());
        assert!(normalize_formats(&[]).is_err());
    }
    #[test]
    fn long_strip_merges_pages_and_splits_when_tall() {
        let dir = std::env::temp_dir().join(format!("kumo-long-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mk = |w: u32, h: u32, col: [u8; 4]| {
            let img = image::RgbaImage::from_pixel(w, h, image::Rgba(col));
            let jp = encode_jpeg(&img, 80).unwrap();
            ("p.jpg".to_string(), jp)
        };
        let pages = vec![
            mk(40, 60, [200, 30, 30, 255]),
            mk(50, 40, [30, 30, 200, 255]),
        ];
        let out = export_long_strip(&pages, &dir, "ch1", 80).unwrap();
        assert_eq!(out.len(), 1);
        let img = image::load_from_memory(&std::fs::read(&out[0]).unwrap())
            .unwrap()
            .to_rgb8();
        // widest page (50) becomes the strip width; 40x60 scales to 50x75 → total 75+40=115
        assert_eq!(img.width(), 50);
        assert_eq!(img.height(), 115);
        // very tall page is split into multiple parts
        let tall = vec![mk(16, LONG_STRIP_MAX_H + 10, [10, 120, 10, 255])];
        let parts = export_long_strip(&tall, &dir, "tall", 70).unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with("tall-fa-long-01.jpg"));
        assert!(parts[1].ends_with("tall-fa-long-02.jpg"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn long_strip_export_in_pipeline_mock() {
        let dir = std::env::temp_dir().join(format!("kumo-long-pipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ch = dir.join("ch1");
        std::fs::create_dir_all(&ch).unwrap();
        // two images + sidecars; mock mode skips AI
        let img = image::RgbaImage::from_pixel(80, 120, image::Rgba([240, 240, 240, 255]));
        image::DynamicImage::ImageRgba8(img)
            .save(ch.join("page1.png"))
            .unwrap();
        std::fs::copy(ch.join("page1.png"), ch.join("page2.png")).unwrap();
        for p in ["page1", "page2"] {
            std::fs::write(
                ch.join(format!("{p}.json")),
                r#"{"bubbles":[{"type":"speech","text":"Hello! Welcome to KUMO.","bbox":[100,100,900,500]}]}"#,
            )
            .unwrap();
        }
        let cfg = Config::default();
        let opts = TranslateOptions {
            input: ch.clone(),
            output: Some(dir.join("out")),
            mock: true,
            force: false,
            no_end_page: false,
            annotations_only: false,
            glossary: None,
            series: None,
            formats: Some(vec!["pdf".into(), "cbz".into(), "long".into()]),
            json: false,
            quality: Some("fast".into()),
            bible: None,
            translate_only: false,
        };
        let rec = run_translate_with_log(&cfg, opts, crate::i18n::Lang::En, &|_| {})
            .unwrap()
            .unwrap();
        assert_eq!(rec.formats, vec!["pdf", "cbz", "long"]);
        assert_eq!(rec.long_images.len(), 1);
        assert!(dir.join("out").join("ch1-fa-long.jpg").is_file());
        assert!(
            !dir.join("out").join("pages").exists(),
            "pages format not selected"
        );
        assert!(dir.join("out").join("ch1-fa.pdf").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
