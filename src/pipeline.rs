//! End-to-end chapter pipeline: load pages → annotations → translation → styled render → PDF/CBZ.
//! Also provides series batch translation and source-text collection for glossary building.

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::annotate::{
    annotate_page_vision, annotations_to_json, cache_file, demo_page_image, is_image_path,
    load_sidecar,
};
use crate::config::{ensure_dir, Config};
use crate::glossary::{self, GlossaryFile};
use crate::i18n::{tr, Lang};
use crate::model::{parse_annotations, Bubble};
use crate::pdf::{encode_jpeg, write_cbz_with_info, write_pdf_refs, ComicInfo, JpegPage};
use crate::render::{make_end_page, render_page};
use crate::text::TextEngine;
use crate::tm::{self, TranslationMemory};
use crate::translate::{mock_translate, shorten_bubbles, translate_bubbles};
use crate::util::{write_atomic, write_atomic_str};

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
fn clear_old_pages(pages_dir: &Path) {
    let Ok(rd) = std::fs::read_dir(pages_dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_file()
            && matches!(
                p.extension().and_then(|x| x.to_str()).map(|s| s.to_lowercase()),
                Some(ref s) if s == "jpg" || s == "jpeg"
            )
        {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Run the full translation pipeline.
pub fn run_translate(cfg: &Config, opts: TranslateOptions, lang: Lang) -> Result<()> {
    let started = Instant::now();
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

    // --- per-series glossary discovery & merge ---
    let mut cfg = cfg.clone();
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
    ensure_dir(&pages_dir)?;

    let mut jpeg_pages: Vec<(String, JpegPage)> = Vec::new();
    let mut pages_cleared = false;
    let mut total_bubbles = 0usize;
    let mut total_translated = 0usize;
    let mut total_tm_hits = 0usize;
    let mut total_shortened = 0usize;
    let mut min_font_overall = 999.0f32;
    let mut history: Vec<(String, String)> = Vec::new();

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
            match annotate_page_vision(&image_path, &cfg, &log) {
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
        if opts.annotations_only {
            write_json(&cache_path, &annotations_to_json(&bubbles))?;
            continue;
        }
        total_bubbles += bubbles.iter().filter(|b| !b.skip).count();
        let (n_tr, tm_hits) = translate_bubbles(
            &mut bubbles,
            &cfg,
            opts.mock,
            &log,
            &mut history,
            if opts.mock { None } else { Some(&mut tm) },
            &series,
        )?;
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
        write_json(&cache_path, &annotations_to_json(&bubbles))?;

        let original = image::open(&image_path)
            .with_context(|| format!("opening {}", image_path.display()))?
            .to_rgba8();
        log(&format!(
            "{} {} / {} — {}",
            tr(lang, "translate.rendering"),
            pi + 1,
            pages.len(),
            stem
        ));
        let (mut rendered, mut stats) = render_page(original.clone(), &bubbles, &mut te, &cfg)?;
        // Auto-shorten lines that overflow even at minimum font size, then re-render once from the
        // untouched original so cleaning/plates are never applied twice.
        if !stats.overflow.is_empty() && !opts.mock && cfg.style.auto_shorten {
            log(&format!(
                "{} bubble(s) overflow on page {} — asking AI for shorter phrasing",
                stats.overflow.len(),
                pi + 1
            ));
            match shorten_bubbles(&mut bubbles, &stats.overflow, &cfg, &log) {
                Ok(n) if n > 0 => {
                    total_shortened += n;
                    write_json(&cache_path, &annotations_to_json(&bubbles))?;
                    let retry = render_page(original.clone(), &bubbles, &mut te, &cfg)?;
                    rendered = retry.0;
                    stats = retry.1;
                    if !stats.overflow.is_empty() {
                        log(&format!(
                            "note: {} bubble(s) still tight after shortening",
                            stats.overflow.len()
                        ));
                    }
                }
                Ok(_) => {}
                Err(e) => log(&format!("auto-shorten skipped: {e}")),
            }
        }
        if stats.bubbles > 0 {
            min_font_overall = min_font_overall.min(stats.min_font);
        }
        if !pages_cleared {
            clear_old_pages(&pages_dir);
            pages_cleared = true;
        }
        let jp = encode_jpeg(&rendered, cfg.render.quality)?;
        let fname = format!("{:03}_{}.jpg", pi + 1, stem);
        write_atomic(&pages_dir.join(&fname), &jp.jpeg)?;
        jpeg_pages.push((fname, jp));
        tm::save_best_effort(&mut tm);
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
        let end = make_end_page(&cfg, &mut te);
        let jp = encode_jpeg(&end, cfg.render.quality)?;
        let fname = "zzz_kumo_end.jpg".to_string();
        write_atomic(&pages_dir.join(&fname), &jp.jpeg)?;
        jpeg_pages.push((fname, jp));
    }

    let pdf_path = work.join(format!("{base}-fa.pdf"));
    let cbz_path = work.join(format!("{base}-fa.cbz"));
    log(&format!(
        "{} ({} {})…",
        tr(lang, "translate.packaging"),
        pages.len(),
        tr(lang, "pipeline.pages")
    ));
    let pdf_refs: Vec<&JpegPage> = jpeg_pages.iter().map(|(_, p)| p).collect();
    write_pdf_refs(
        &pdf_path,
        &pdf_refs,
        &format!("{base} — KUMO"),
        cfg.render.max_width as f32,
    )?;
    let number = extract_trailing_number(&base);
    let info = ComicInfo {
        title: base.clone(),
        series: series.clone(),
        number,
        language: cfg.target_language.clone(),
        writer: Some(cfg.branding.team_name.clone()),
        page_count: jpeg_pages.len(),
    };
    let cbz_files: Vec<(String, Vec<u8>)> = jpeg_pages
        .iter()
        .map(|(n, p)| (n.clone(), p.jpeg.clone()))
        .collect();
    write_cbz_with_info(&cbz_path, &cbz_files, Some(&info))?;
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
        pdf: pdf_path.display().to_string(),
        cbz: cbz_path.display().to_string(),
    };
    let _ = write_json(
        &work.join("kumo-report.json"),
        &serde_json::to_value(&record)?,
    );
    append_history(&record);
    log(&format!(
        "{}: {} {} — {} {} ({} {:.1}s, min font {:.1}px)",
        tr(lang, "translate.finished"),
        pages.len(),
        tr(lang, "pipeline.pages"),
        total_bubbles,
        tr(lang, "pipeline.bubbles"),
        tr(lang, "common.done"),
        elapsed,
        record.min_font
    ));
    log(&format!(
        "{}: {}",
        tr(lang, "translate.outputs"),
        work.display()
    ));
    log(&format!("  PDF: {}", pdf_path.display()));
    log(&format!("  CBZ: {}", cbz_path.display()));
    log(&format!("  JPG pages: {}", pages_dir.display()));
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
            if e.file_type().is_dir() {
                // still descend? walkdir filter_entry not used; just ignore candidates
            }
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
            if ext == "cbz" || ext == "zip" {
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
    found.sort_by_key(|a| a.0.to_lowercase());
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
    })
}

fn dir_has_images(p: &Path) -> bool {
    std::fs::read_dir(p)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().is_file() && is_image_path(&e.path()))
        })
        .unwrap_or(false)
}

/// Translate every chapter folder / CBZ found under `input` into `output` (default `<input>-kumo`).
pub fn run_series(cfg: &Config, opts: SeriesOptions, lang: Lang) -> Result<()> {
    let log = |m: &str| println!("[kumo] {m}");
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
    let mut done = 0usize;
    let mut skipped = 0usize;
    let mut failed: Vec<(String, String)> = Vec::new();
    for (idx, (name, path)) in chapters.iter().enumerate() {
        let out_dir = out_root.join(name);
        let base = chapter_base_name(path);
        if opts.skip_existing && out_dir.join(format!("{base}-fa.pdf")).is_file() {
            skipped += 1;
            log(&format!(
                "[{}/{}] skip existing: {}",
                idx + 1,
                chapters.len(),
                name
            ));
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
            output: Some(out_dir),
            mock: opts.mock,
            force: opts.force,
            no_end_page: opts.no_end_page,
            annotations_only: false,
            glossary: opts.glossary.clone(),
            series: Some(series_name.clone()),
        };
        match run_translate(cfg, chapter_opts, lang) {
            Ok(()) => done += 1,
            Err(e) => {
                log(&format!("chapter failed: {name}: {e:#}"));
                failed.push((name.clone(), format!("{e:#}")));
            }
        }
    }
    log(&format!(
        "series finished: {} translated, {} skipped, {} failed",
        done,
        skipped,
        failed.len()
    ));
    if !failed.is_empty() {
        let names: Vec<String> = failed.iter().map(|(n, _)| n.clone()).collect();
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
    let cache_dir = input.join("_cache").join("annotations");
    if cache_dir.is_dir() {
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
        .filter(|p| p.is_file() && is_image_path(p))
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
    write_cbz_with_info(
        &cbz,
        &files
            .iter()
            .map(|(n, p)| (n.clone(), p.jpeg.clone()))
            .collect::<Vec<_>>(),
        Some(&info),
    )?;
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
}
