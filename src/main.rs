//! KUMO — bilingual AI-powered manga & manhwa translation studio (Rust).

mod ai;
mod annotate;
mod config;
mod console;
mod doctor;
mod dream;
mod glossary;
mod i18n;
mod learn;
mod mcp;
mod model;
mod novel;
mod pdf;
mod pipeline;
mod qa;
mod render;
mod text;
mod tm;
mod translate;
mod tui;
mod ui;
mod util;

use anyhow::{anyhow, Result};
use clap::{CommandFactory, Parser, Subcommand};
use std::io::IsTerminal;
use std::path::PathBuf;

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::glossary::GlossaryFile;
use crate::i18n::{tr, Lang};

#[derive(Parser)]
#[command(name = "kumo", version, about = "KUMO — AI-powered manga & manhwa translation studio / استودیوی ترجمه‌ی مانگا و مانهوا", long_about = None)]
struct Cli {
    /// Path to config.toml (default: ~/.kumo/config.toml or $KUMO_HOME/config.toml)
    #[arg(long, global = true)]
    config: Option<String>,
    /// UI language: en | fa
    #[arg(long, global = true)]
    lang: Option<String>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create or update ~/.kumo/config.toml (API URL/key/model, language)
    Init {
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        vision_model: Option<String>,
        #[arg(long)]
        ui_lang: Option<String>,
        #[arg(long)]
        target_lang: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Show the active configuration (API key is redacted)
    Config {
        #[arg(long)]
        json: bool,
    },
    /// Run diagnostics, and optionally ask the configured AI to debug/improve your setup
    Doctor {
        #[arg(long)]
        ai: bool,
        #[arg(long)]
        json: bool,
    },
    /// Translate a chapter (folder of images, CBZ/ZIP archive, or a single image)
    Translate {
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Offline mock mode (no API calls)
        #[arg(long)]
        mock: bool,
        /// Ignore cached annotations/translations
        #[arg(long)]
        force: bool,
        #[arg(long)]
        no_end_page: bool,
        /// Only produce sidecar annotation JSON (no rendering)
        #[arg(long)]
        annotations_only: bool,
        /// Translate bubbles and update the cache/report without rendering (review first, render later)
        #[arg(long)]
        translate_only: bool,
        /// Explicit series glossary file (otherwise glossary.toml is auto-discovered)
        #[arg(long)]
        glossary: Option<PathBuf>,
        /// Series name recorded in reports / translation memory (auto-derived when omitted)
        #[arg(long)]
        series: Option<String>,
        /// Output formats: comma list of pdf,cbz,pages,long (default from config [output].formats)
        #[arg(long)]
        formats: Option<String>,
        /// Print a machine-readable JSON report on stdout (logs go to stderr)
        #[arg(long)]
        json: bool,
        /// Translation quality: fast | balanced | high | ultra (default: config style.quality)
        #[arg(long)]
        quality: Option<String>,
        /// Explicit story-bible.md (otherwise auto-discovered like glossary.toml)
        #[arg(long)]
        bible: Option<PathBuf>,
    },
    /// Translate every chapter folder / CBZ inside a series folder
    Series {
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        mock: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        no_end_page: bool,
        /// Skip chapters whose PDF already exists in the output folder
        #[arg(long)]
        skip_existing: bool,
        #[arg(long)]
        glossary: Option<PathBuf>,
        /// Output formats: comma list of pdf,cbz,pages,long
        #[arg(long)]
        formats: Option<String>,
        /// Print a JSON summary on stdout (logs go to stderr)
        #[arg(long)]
        json: bool,
        /// Translation quality: fast | balanced | high | ultra
        #[arg(long)]
        quality: Option<String>,
        /// Explicit story-bible.md
        #[arg(long)]
        bible: Option<PathBuf>,
    },
    /// Manage a per-series glossary (glossary.toml: names, terms, extra style rules)
    Glossary {
        /// Glossary file to use (default: ./glossary.toml)
        #[arg(long)]
        file: Option<PathBuf>,
        #[command(subcommand)]
        cmd: GlossaryCmd,
    },
    /// Inspect or manage the persistent translation memory (~/.kumo/tm.json)
    Tm {
        #[command(subcommand)]
        cmd: TmCmd,
    },
    /// Show aggregate stats from your translation history
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// Learn translations from edited caches/sidecars into the translation memory
    Learn {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Run the heuristic QA checks over cached annotations/sidecars (free, no AI calls)
    Qa {
        path: PathBuf,
        #[arg(long)]
        glossary: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Exit with an error if any issue is found (useful for CI / agents)
        #[arg(long)]
        strict: bool,
    },
    /// Translate a light novel / web novel (EPUB, TXT, MD, HTML) into Persian PDF, EPUB, MD, TXT
    Novel {
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Output formats: comma list of pdf,epub,md,txt,pages (default from config [novel].formats)
        #[arg(long)]
        formats: Option<String>,
        #[arg(long)]
        mock: bool,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        glossary: Option<PathBuf>,
        #[arg(long)]
        series: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        author: Option<String>,
        /// Tone override: colloquial | formal
        #[arg(long)]
        tone: Option<String>,
        /// Print a machine-readable JSON report on stdout (logs go to stderr)
        #[arg(long)]
        json: bool,
        /// Translation quality: fast | balanced | high | ultra
        #[arg(long)]
        quality: Option<String>,
        /// Explicit story-bible.md
        #[arg(long)]
        bible: Option<PathBuf>,
    },
    /// Render the offline demo chapter (no API key needed)
    Demo {
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Ask the configured AI assistant a question (optionally with a file as context)
    Ask {
        prompt: Vec<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// List ideas mined from TODO / IDEAS / NOTES files and the pin queue
    Ideas {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Pin an idea for the next Dream night
    Pin { text: Vec<String> },
    /// Dream mode: turn unfinished notes/TODOs into specs and run an optional agent overnight
    Dream {
        #[arg(long)]
        workspace: Option<String>,
        /// Stop at local time HH:MM
        #[arg(long)]
        until: Option<String>,
        /// Time budget, e.g. 90m, 2h, 1h30m
        #[arg(long)]
        duration: Option<String>,
        #[arg(long)]
        max_tasks: Option<usize>,
        #[arg(long)]
        dry_run: bool,
        /// External agent command ({prompt} is replaced with the task prompt, {prompt_file} with PROMPT.md)
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        mock: bool,
    },
    /// Show the latest morning report, or REPORT.md from a dream folder
    Report {
        #[arg(long)]
        dir: Option<String>,
    },
    /// Open the bilingual local web dashboard
    Ui {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Also open the dashboard in your default browser
        #[arg(long)]
        open: bool,
    },
    /// Start the studio dashboard in a clean app window (Edge/Chrome --app on Windows) or your browser
    Studio {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
    },
    /// Run as an MCP (Model Context Protocol) stdio server so AI agents can call KUMO as a tool
    Mcp,
}

#[derive(Subcommand)]
enum GlossaryCmd {
    /// Show terms and extra rules in the glossary file
    List,
    /// Add or update a term: source English => Persian translation
    Add { source: String, target: String },
    /// Remove a term by its source text
    Remove { source: String },
    /// Add a free-form series style rule
    Rule { text: Vec<String> },
    /// Build/expand the glossary from a chapter's annotation cache/sidecar using AI
    Extract {
        input: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Ignore the existing file and rebuild from scratch
        #[arg(long)]
        force: bool,
        /// Also build/update a story-bible.md (characters, voices, jokes, continuity) next to the glossary
        #[arg(long)]
        bible: bool,
    },
}

#[derive(Subcommand)]
enum TmCmd {
    /// Show translation-memory size, reuse count and path
    Stats,
    /// Search remembered lines (source or translation)
    Search { query: Vec<String> },
    /// Export the whole TM as a TSV file (for spreadsheets / CAT tools)
    Export { output: PathBuf },
    /// Delete all remembered translations
    Clear {
        #[arg(long)]
        yes: bool,
    },
}

fn run_glossary(cfg: &Config, lang: Lang, file: Option<PathBuf>, cmd: &GlossaryCmd) -> Result<()> {
    let default_file = || {
        file.clone()
            .unwrap_or_else(|| PathBuf::from("glossary.toml"))
    };
    match cmd {
        GlossaryCmd::List => {
            let path = default_file();
            let g = GlossaryFile::load(&path)?;
            if g.is_empty() {
                println!(
                    "{}",
                    if lang.is_fa() {
                        "واژه‌نامه خالی است."
                    } else {
                        "Glossary is empty."
                    }
                );
            }
            if !g.series.is_empty() {
                println!(
                    "{}: {}",
                    if lang.is_fa() { "سری" } else { "series" },
                    g.series
                );
            }
            println!("{} ({}):", path.display(), g.terms.len());
            for (k, v) in &g.terms {
                println!("  {k} => {v}");
            }
            if !g.extra_rules.is_empty() {
                println!(
                    "{}:",
                    if lang.is_fa() {
                        "قوانین سبک"
                    } else {
                        "extra rules"
                    }
                );
                for r in &g.extra_rules {
                    println!("  - {r}");
                }
            }
        }
        GlossaryCmd::Add { source, target } => {
            let path = default_file();
            let mut g = if path.is_file() {
                GlossaryFile::load(&path)?
            } else {
                GlossaryFile::default()
            };
            g.terms
                .insert(source.trim().to_string(), target.trim().to_string());
            g.save(&path)?;
            println!(
                "✓ {} => {}  ({})",
                source.trim(),
                target.trim(),
                path.display()
            );
        }
        GlossaryCmd::Remove { source } => {
            let path = default_file();
            let mut g = GlossaryFile::load(&path)
                .map_err(|_| anyhow!("glossary not found: {}", path.display()))?;
            if g.terms.remove(source.trim()).is_some() {
                g.save(&path)?;
                println!("✓ removed: {}  ({})", source.trim(), path.display());
            } else {
                return Err(anyhow!("term not found in glossary: {}", source.trim()));
            }
        }
        GlossaryCmd::Rule { text } => {
            let path = default_file();
            let mut g = if path.is_file() {
                GlossaryFile::load(&path)?
            } else {
                GlossaryFile::default()
            };
            let rule = text.join(" ").trim().to_string();
            if rule.is_empty() {
                return Err(anyhow!("rule text is empty"));
            }
            if !g.extra_rules.iter().any(|r| r == &rule) {
                g.extra_rules.push(rule.clone());
            }
            g.save(&path)?;
            println!("✓ rule added  ({})", path.display());
        }
        GlossaryCmd::Extract {
            input,
            out,
            force,
            bible: make_bible,
        } => {
            if !input.exists() {
                return Err(anyhow!("input not found: {}", input.display()));
            }
            let texts = pipeline::collect_source_texts(input)?;
            if texts.is_empty() {
                return Err(anyhow!(
                    "no annotation cache / sidecar text found in {}. First run: kumo translate {} --annotations-only (needs the vision model or sidecar JSON files).",
                    input.display(),
                    input.display()
                ));
            }
            let path = out.clone().unwrap_or_else(|| {
                let base = if input.is_dir() {
                    input.clone()
                } else {
                    input
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."))
                };
                base.join("glossary.toml")
            });
            let existing = if path.is_file() && !*force {
                GlossaryFile::load(&path)?
            } else {
                GlossaryFile::default()
            };
            let series = if !existing.series.trim().is_empty() {
                existing.series.clone()
            } else {
                input
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "series".into())
            };
            let before = existing.terms.len();
            println!(
                "☁️  {} {} {}...",
                if lang.is_fa() {
                    "ساخت واژه‌نامه از"
                } else {
                    "Building glossary from"
                },
                texts.len(),
                if lang.is_fa() {
                    "خط داستان"
                } else {
                    "lines"
                }
            );
            let built = glossary::extract_from_texts(cfg, &texts, &existing, &series)?;
            built.save(&path)?;
            let added = built.terms.len().saturating_sub(before);
            println!(
                "✓ {} ({} {}, {} {}) → {}",
                if lang.is_fa() {
                    "واژه‌نامه ذخیره شد"
                } else {
                    "Glossary saved"
                },
                built.terms.len(),
                if lang.is_fa() { "واژه" } else { "terms" },
                built.extra_rules.len(),
                if lang.is_fa() { "قانون" } else { "rules" },
                path.display()
            );
            println!("  +{added} new; next `kumo translate` will pick it up automatically");
            if *make_bible {
                let bible_dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."));
                let bible_path = bible_dir.join("story-bible.md");
                let existing_bible = if *force {
                    String::new()
                } else {
                    std::fs::read_to_string(&bible_path).unwrap_or_default()
                };
                println!(
                    "☁️  {} {}",
                    if lang.is_fa() {
                        "در حال ساخت/به‌روزرسانی انجیل داستان…"
                    } else {
                        "Building / updating the story bible…"
                    },
                    bible_path.display()
                );
                match glossary::extract_bible(cfg, &texts, &existing_bible, &series, &built) {
                    Ok(md) => {
                        glossary::save_bible(&bible_path, &md)?;
                        println!(
                            "✓ {} ({} chars) → {}",
                            if lang.is_fa() {
                                "انجیل داستان ذخیره شد"
                            } else {
                                "Story bible saved"
                            },
                            md.chars().count(),
                            bible_path.display()
                        );
                    }
                    Err(e) => println!(
                        "⚠️  {}: {e:#}",
                        if lang.is_fa() {
                            "ساخت انجیل داستان ناموفق بود"
                        } else {
                            "Story bible generation failed"
                        }
                    ),
                }
            }
        }
    }
    Ok(())
}

fn run_tm(lang: Lang, cmd: &TmCmd) -> Result<()> {
    let mut tm = tm::TranslationMemory::open_default();
    match cmd {
        TmCmd::Stats => {
            let (entries, uses, series) = tm.stats();
            println!(
                "{}: {}",
                if lang.is_fa() {
                    "فایل حافظه‌ی ترجمه"
                } else {
                    "Translation memory file"
                },
                tm.path().display()
            );
            println!(
                "  {}: {entries}",
                if lang.is_fa() {
                    "عبارت‌ها"
                } else {
                    "entries"
                }
            );
            println!(
                "  {}: {uses}",
                if lang.is_fa() {
                    "دفعات استفاده"
                } else {
                    "total uses"
                }
            );
            println!(
                "  {}: {series}",
                if lang.is_fa() {
                    "سری‌ها"
                } else {
                    "series"
                }
            );
        }
        TmCmd::Search { query } => {
            let needle = query.join(" ");
            let hits = tm::search(&tm, &needle, 25);
            if hits.is_empty() {
                println!(
                    "{}",
                    if lang.is_fa() {
                        "چیزی پیدا نشد."
                    } else {
                        "No matches."
                    }
                );
            }
            for e in hits {
                println!(
                    "{}  =>  {}   [{} · {} · ×{} · {}]",
                    e.source,
                    e.translation,
                    e.kind,
                    e.target,
                    e.count,
                    if e.series.is_empty() {
                        "—"
                    } else {
                        e.series.as_str()
                    }
                );
            }
        }
        TmCmd::Export { output } => {
            let path = if output.is_absolute() {
                output.clone()
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(output)
            };
            let mut out = String::from(
                "source	translation	kind	target	count	series
",
            );
            let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
            for e in tm.entries() {
                out.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\n",
                    clean(&e.source),
                    clean(&e.translation),
                    clean(&e.kind),
                    clean(&e.target),
                    e.count,
                    clean(&e.series)
                ));
            }
            util::write_atomic_str(&path, &out)?;
            println!(
                "✓ {} {}",
                if lang.is_fa() {
                    "خروجی ذخیره شد:"
                } else {
                    "Exported"
                },
                path.display()
            );
        }
        TmCmd::Clear { yes } => {
            if !*yes {
                return Err(anyhow!(
                    "pass --yes to clear the translation memory ({})",
                    tm.path().display()
                ));
            }
            tm.clear();
            tm.save()?;
            println!("✓ {} cleared", tm.path().display());
        }
    }
    Ok(())
}

fn run_stats(lang: Lang, json: bool) -> Result<()> {
    let hist = pipeline::load_history();
    let mut pages = 0usize;
    let mut bubbles = 0usize;
    let mut translated = 0usize;
    let mut tm_hits = 0usize;
    let mut shortened = 0usize;
    let mut seconds = 0.0f64;
    let mut chapters: Vec<String> = Vec::new();
    let mut series: Vec<String> = Vec::new();
    for r in &hist {
        pages += r.pages;
        bubbles += r.bubbles;
        translated += r.translated;
        tm_hits += r.tm_hits;
        shortened += r.shortened;
        seconds += r.duration_secs;
        if !chapters.contains(&r.chapter) {
            chapters.push(r.chapter.clone());
        }
        if !r.series.is_empty() && !series.contains(&r.series) {
            series.push(r.series.clone());
        }
    }
    let nh = novel::load_novel_history();
    let novel_pages: usize = nh.iter().map(|r| r.pages).sum();
    let novel_paras: usize = nh.iter().map(|r| r.paragraphs).sum();
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "runs": hist.len(), "chapters": chapters.len(), "series": series,
                "pages": pages, "bubbles": bubbles, "translated": translated,
                "tm_hits": tm_hits, "shortened": shortened, "total_seconds": seconds,
                "novel": {"runs": nh.len(), "pages": novel_pages, "paragraphs": novel_paras, "history": nh},
                "history": hist,
            }))?
        );
        return Ok(());
    }
    let fa = lang.is_fa();
    println!(
        "☁️  {}",
        if fa {
            "آمار کومو"
        } else {
            "KUMO Stats"
        }
    );
    println!("  {}: {}", if fa { "اجراها" } else { "runs" }, hist.len());
    println!(
        "  {}: {}",
        if fa { "فصل‌ها" } else { "chapters" },
        chapters.len()
    );
    println!(
        "  {}: {}",
        if fa { "سری‌ها" } else { "series" },
        series.len()
    );
    println!("  {}: {pages}", if fa { "صفحه‌ها" } else { "pages" });
    println!("  {}: {bubbles}", if fa { "حباب‌ها" } else { "bubbles" });
    println!(
        "  {}: {translated}",
        if fa {
            "ترجمه با AI"
        } else {
            "AI translations"
        }
    );
    println!(
        "  {}: {tm_hits}",
        if fa {
            "استفاده از حافظه‌ی ترجمه"
        } else {
            "TM reuses"
        }
    );
    println!(
        "  {}: {shortened}",
        if fa {
            "خط‌های کوتاه‌شده"
        } else {
            "auto-shortened lines"
        }
    );
    println!(
        "  {}: {:.1}s",
        if fa { "زمان کل" } else { "total time" },
        seconds
    );
    if !nh.is_empty() {
        println!(
            "  {}: {} ({} {}, {} {})",
            if fa { "رمان‌ها" } else { "novels" },
            nh.len(),
            novel_pages,
            if fa { "صفحه" } else { "pages" },
            novel_paras,
            if fa { "پاراگراف" } else { "paragraphs" }
        );
    }
    Ok(())
}

fn load_cfg(cli: &Cli) -> Result<(Config, Lang)> {
    let cfg = Config::load(cli.config.as_deref())?;
    let lang = Lang::parse(cli.lang.as_deref().unwrap_or(&cfg.language));
    Ok((cfg, lang))
}

fn main() {
    console::init();
    if let Err(e) = run() {
        eprintln!("[kumo] error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let Some(cmd) = cli.cmd.as_ref() else {
        // Friendly no-argument experience (double-click friendly on Windows):
        // interactive TTY → clean menu; scripts/pipes → help text.
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            return tui::run_menu(cli.config.clone(), cli.lang.clone());
        }
        let mut c = Cli::command();
        let _ = c.print_help();
        println!("\nTips: `kumo studio` opens the dashboard  •  `kumo demo` runs offline  •  `kumo mcp` exposes KUMO to AI agents");
        return Ok(());
    };
    match cmd {
        Cmd::Init {
            api_key,
            base_url,
            model,
            vision_model,
            ui_lang,
            target_lang,
            force,
        } => {
            let lang_arg = cli.lang.clone();
            let cfg_path = Config::resolve_path(cli.config.as_deref());
            let existed = cfg_path.exists();
            let (path, created) = Config::init_file(cli.config.as_deref(), *force)?;
            let mut cfg = Config::load(cli.config.as_deref())?;
            let mut changed = created;
            if let Some(v) = api_key {
                cfg.ai.api_key = v.clone();
                changed = true;
            }
            if let Some(v) = base_url {
                cfg.ai.base_url = v.clone();
                changed = true;
            }
            if let Some(v) = model {
                cfg.ai.model = v.clone();
                changed = true;
            }
            if let Some(v) = vision_model {
                cfg.ai.vision_model = v.clone();
                changed = true;
            }
            if let Some(v) = target_lang {
                cfg.target_language = v.clone();
                changed = true;
            }
            if let Some(v) = ui_lang.clone().or_else(|| lang_arg.clone()) {
                cfg.language = v;
                changed = true;
            }
            if changed {
                cfg.save(cli.config.as_deref())?;
            }
            let lang = Lang::parse(&cfg.language);
            if created {
                println!("✓ {}: {}", tr(lang, "config.created"), path.display());
            } else if changed {
                println!("✓ {}: {}", tr(lang, "config.saved"), path.display());
            } else if existed {
                println!(
                    "[{}] {}: {}",
                    tr(lang, "common.info"),
                    tr(lang, "config.exists"),
                    path.display()
                );
            }
            println!("  {}", tr(lang, "config.path"));
            println!(
                "  api_key: {}",
                if cfg.ai.api_key.trim().is_empty() {
                    tr(lang, "common.not_set")
                } else {
                    "••••••••"
                }
            );
            println!("  base_url: {}", cfg.ai.base_url);
            println!(
                "  model: {}   vision_model: {}",
                cfg.ai.model,
                if cfg.ai.vision_model.trim().is_empty() {
                    tr(lang, "common.not_set")
                } else {
                    cfg.ai.vision_model.as_str()
                }
            );
            println!(
                "  language: {}   target_language: {}",
                cfg.language, cfg.target_language
            );
            println!("\n  Next: kumo doctor  •  kumo demo  •  kumo ui");
        }
        Cmd::Config { json } => {
            let cfg = Config::load(cli.config.as_deref())?;
            let path = Config::resolve_path(cli.config.as_deref());
            if *json {
                println!("{}", serde_json::to_string_pretty(&cfg.public_json())?);
            } else {
                println!("# {}", path.display());
                let mut red = cfg.clone();
                if !red.ai.api_key.trim().is_empty() {
                    red.ai.api_key = "••••••••".into();
                }
                println!("{}", toml::to_string_pretty(&red)?);
            }
        }
        Cmd::Doctor { ai, json } => {
            let (cfg, lang) = load_cfg(&cli)?;
            doctor::run_doctor(&cfg, lang, *ai, *json, cli.config.as_deref())?;
        }
        Cmd::Translate {
            input,
            output,
            mock,
            force,
            no_end_page,
            annotations_only,
            translate_only,
            glossary,
            series,
            formats,
            json,
            quality,
            bible,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let opts = pipeline::TranslateOptions {
                input: input.clone(),
                output: output.clone(),
                mock: *mock,
                force: *force,
                no_end_page: *no_end_page,
                annotations_only: *annotations_only,
                glossary: glossary.clone(),
                series: series.clone(),
                formats: formats.as_ref().map(|f| vec![f.clone()]),
                json: *json,
                quality: quality.clone(),
                bible: bible.clone(),
                translate_only: *translate_only,
            };
            pipeline::run_translate(&cfg, opts, lang)?;
        }
        Cmd::Series {
            input,
            output,
            mock,
            force,
            no_end_page,
            skip_existing,
            glossary,
            formats,
            json,
            quality,
            bible,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let opts = pipeline::SeriesOptions {
                input: input.clone(),
                output: output.clone(),
                mock: *mock,
                force: *force,
                no_end_page: *no_end_page,
                skip_existing: *skip_existing,
                glossary: glossary.clone(),
                formats: formats.as_ref().map(|f| vec![f.clone()]),
                json: *json,
                quality: quality.clone(),
                bible: bible.clone(),
            };
            pipeline::run_series(&cfg, opts, lang)?;
        }
        Cmd::Glossary { file, cmd } => {
            let (cfg, lang) = load_cfg(&cli)?;
            run_glossary(&cfg, lang, file.clone(), cmd)?;
        }
        Cmd::Tm { cmd } => {
            let (_, lang) = load_cfg(&cli)?;
            run_tm(lang, cmd)?;
        }
        Cmd::Stats { json } => {
            let (_, lang) = load_cfg(&cli)?;
            run_stats(lang, *json)?;
        }
        Cmd::Learn { path, json } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let rep = learn::learn_from_path(&cfg, path)?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&rep)?);
            } else {
                let fa = lang.is_fa();
                println!(
                    "{}: {} {}, {} {}, {} {} {}",
                    if fa {
                        "یادگیری از کش‌ها"
                    } else {
                        "Learned from caches"
                    },
                    rep.annotation_files,
                    if fa {
                        "فایل حباب"
                    } else {
                        "annotation file(s)"
                    },
                    rep.novel_files,
                    if fa {
                        "فایل رمان"
                    } else {
                        "novel file(s)"
                    },
                    rep.pairs_found,
                    if fa { "جفت" } else { "pair(s)" },
                    if fa { "پردازش شد" } else { "processed" }
                );
                println!(
                    "  {}: {}   {}: {}",
                    if fa {
                        "به‌روزرسانی/جدید"
                    } else {
                        "new or updated"
                    },
                    rep.pairs_updated,
                    if fa {
                        "کل حافظه‌ی ترجمه"
                    } else {
                        "TM entries"
                    },
                    rep.tm_entries
                );
            }
        }
        Cmd::Qa {
            path,
            glossary,
            json,
            strict,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let report = qa::check_path(&cfg, path, glossary.as_deref())?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                let fa = lang.is_fa();
                println!(
                    "☁️  {}: {} {}, {} {}, {} {}",
                    if fa {
                        "بررسی کیفیت"
                    } else {
                        "QA report"
                    },
                    report.pages,
                    if fa { "صفحه" } else { "page(s)" },
                    report.bubbles,
                    if fa { "حباب" } else { "bubble(s)" },
                    report.issues,
                    if fa { "مشکل" } else { "issue(s)" }
                );
                if !report.by_kind.is_empty() {
                    let summary: Vec<String> = report
                        .by_kind
                        .iter()
                        .map(|(k, n)| format!("{k}×{n}"))
                        .collect();
                    println!("  {}", summary.join(", "));
                }
                for d in report.details.iter().take(120) {
                    println!(
                        "  - [{}#{} {}] {}: {}",
                        d.file, d.index, d.kind, d.issue_kind, d.detail
                    );
                    println!(
                        "      {}: {}",
                        if fa { "مبدأ" } else { "src" },
                        d.source.chars().take(80).collect::<String>()
                    );
                    println!(
                        "      {}: {}",
                        if fa { "ترجمه" } else { "tr" },
                        d.translation.chars().take(80).collect::<String>()
                    );
                }
                if report.details.len() > 120 {
                    println!("  … +{}", report.details.len() - 120);
                }
            }
            if *strict && report.issues > 0 {
                return Err(anyhow!("QA found {} issue(s)", report.issues));
            }
        }
        Cmd::Novel {
            input,
            output,
            formats,
            mock,
            force,
            glossary,
            series,
            title,
            author,
            tone,
            json,
            quality,
            bible,
        } => {
            let (cfg, _lang) = load_cfg(&cli)?;
            let opts = novel::NovelOptions {
                input: input.clone(),
                output: output.clone(),
                formats: formats.as_ref().map(|f| vec![f.clone()]),
                mock: *mock,
                force: *force,
                glossary: glossary.clone(),
                series: series.clone(),
                title: title.clone(),
                author: author.clone(),
                tone: tone.clone(),
                json: *json,
                quality: quality.clone(),
                bible: bible.clone(),
            };
            novel::run_novel(&cfg, opts)?;
        }
        Cmd::Demo { output } => {
            let (cfg, lang) = load_cfg(&cli)?;
            pipeline::run_demo(&cfg, output.clone(), lang)?;
        }
        Cmd::Ask { prompt, file } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let mut text = prompt.join(" ");
            if let Some(f) = file {
                let content = std::fs::read_to_string(f)
                    .map_err(|e| anyhow!("reading {}: {e}", f.display()))?;
                text.push_str("\n\n--- context file: ");
                text.push_str(&f.display().to_string());
                text.push_str(" ---\n");
                text.push_str(&content);
            }
            if text.trim().is_empty() {
                return Err(anyhow!("{}", tr(lang, "ask.empty")));
            }
            let client = AiClient::from_config(&cfg, false)
                .map_err(|e| anyhow!("{}\n{e}", tr(lang, "pipeline.api_missing")))?;
            let lang_name = if lang.is_fa() { "Persian" } else { "English" };
            let system = format!("You are KUMO Assistant, the AI companion inside the KUMO manga/manhwa translation studio. Answer clearly and practically in {lang_name}. Help with configuration, translation quality, debugging and development ideas.");
            println!("[kumo] {}", tr(lang, "ask.thinking"));
            let reply = client.chat(&[msg_system(&system), msg_user(&text)])?;
            println!("\n{}\n", reply.trim());
        }
        Cmd::Ideas { workspace, json } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let ideas = dream::mine_ideas(&cfg, workspace.as_deref());
            if *json {
                println!("{}", serde_json::to_string_pretty(&ideas)?);
            } else if ideas.is_empty() {
                println!("{}", tr(lang, "ideas.none"));
            } else {
                println!("{} ({})", tr(lang, "ideas.title"), ideas.len());
                for (i, idea) in ideas.iter().enumerate() {
                    println!(
                        "{:2}. [{}] {}  —  {}",
                        i + 1,
                        idea.score,
                        idea.title,
                        idea.source
                    );
                }
            }
        }
        Cmd::Pin { text } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let t = text.join(" ").trim().to_string();
            if t.is_empty() {
                return Err(anyhow!("empty idea"));
            }
            let q = Config::home_path("queue.md");
            if let Some(p) = q.parent() {
                std::fs::create_dir_all(p)?;
            }
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&q)?;
            writeln!(f, "- {t}")?;
            let _ = cfg;
            println!("✓ {}: {}", tr(lang, "pin.saved"), q.display());
        }
        Cmd::Dream {
            workspace,
            until,
            duration,
            max_tasks,
            dry_run,
            agent,
            mock,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let opts = dream::DreamOptions {
                workspace: workspace.clone(),
                until: until.clone(),
                duration: duration.clone(),
                max_tasks: *max_tasks,
                dry_run: *dry_run,
                agent: agent.clone(),
                mock: *mock,
            };
            let res = dream::run_dream(&cfg, opts, lang)?;
            if !res.tasks.is_empty() {
                println!(
                    "  {}: {} ({} task(s))",
                    tr(lang, "dream.title"),
                    res.day_dir.display(),
                    res.tasks.len()
                );
            }
            if !res.report_path.as_os_str().is_empty() {
                println!(
                    "  {}: {}",
                    tr(lang, "dream.report"),
                    res.report_path.display()
                );
            } else {
                println!("  {}: {}", tr(lang, "dream.ideas_found"), res.ideas_count);
            }
        }
        Cmd::Report { dir } => {
            let (_, lang) = load_cfg(&cli)?;
            let found = if let Some(d) = dir {
                let p = PathBuf::from(d);
                let rp = if p.is_dir() { p.join("REPORT.md") } else { p };
                std::fs::read_to_string(&rp).ok().map(|txt| (rp, txt))
            } else {
                dream::latest_report()
            };
            match found {
                Some((path, txt)) => {
                    println!("# {}\n\n{}", path.display(), txt);
                }
                None => println!("{}", tr(lang, "report.none")),
            }
        }
        Cmd::Ui { port, host, open } => {
            ui::run_ui(cli.config.clone(), cli.lang.clone(), *port, host, *open)?;
        }
        Cmd::Studio { port, host } => {
            ui::run_ui(cli.config.clone(), cli.lang.clone(), *port, host, true)?;
        }
        Cmd::Mcp => {
            mcp::run_mcp(cli.config.clone(), cli.lang.clone())?;
        }
    }
    Ok(())
}
