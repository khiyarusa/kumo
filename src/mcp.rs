//! KUMO MCP server — exposes KUMO as a set of tools for AI agents over the Model Context
//! Protocol (JSON-RPC 2.0 on stdin/stdout, no extra dependencies).
//!
//! Run with `kumo mcp`. stdout carries ONLY protocol messages; every translation log is captured
//! and returned inside the tool result so agents get structured data plus diagnostics.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::doctor::collect_report;
use crate::dream;
use crate::glossary::{self, GlossaryFile};
use crate::i18n::Lang;
use crate::learn;
use crate::novel::{self, NovelOptions};
use crate::pipeline::{self, SeriesOptions, TranslateOptions};
use crate::qa;
use crate::tm::{self, TranslationMemory};

pub struct McpServer {
    pub cfg_path: Option<String>,
    pub lang_override: Option<String>,
}

fn arg_str(a: &Value, k: &str) -> Option<String> {
    a.get(k)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn arg_bool(a: &Value, k: &str) -> bool {
    a.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}

fn arg_u64(a: &Value, k: &str) -> Option<u64> {
    a.get(k).and_then(|v| v.as_u64())
}

/// Accept `"pdf,long"` or `["pdf","long"]` for format arguments.
fn arg_formats(a: &Value, k: &str) -> Option<Vec<String>> {
    let v = a.get(k)?;
    if let Some(s) = v.as_str() {
        return Some(vec![s.to_string()]);
    }
    if let Some(arr) = v.as_array() {
        let list: Vec<String> = arr
            .iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.to_string())
            .collect();
        if !list.is_empty() {
            return Some(list);
        }
    }
    None
}

struct Logs {
    lines: RefCell<Vec<String>>,
}

impl Logs {
    fn new() -> Self {
        Self {
            lines: RefCell::new(Vec::new()),
        }
    }
    fn push(&self, m: &str) {
        let mut v = self.lines.borrow_mut();
        if v.len() < 400 {
            v.push(m.to_string());
        }
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lines.borrow_mut())
    }
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required
        }
    })
}

/// Tool catalogue with JSON Schemas. Kept verbose on purpose: agents choose tools from these.
pub fn tool_defs() -> Vec<Value> {
    vec![
        tool(
            "kumo_status",
            "Show KUMO version, active configuration (API key is never exposed), output formats, translation-memory size and history stats. Read-only and free (no AI call).",
            json!({}),
            &[],
        ),
        tool(
            "kumo_annotate",
            "Read bubble annotations from page images without rendering. Uses the vision model unless sidecar JSON files exist (or cached annotations are present). Cheap first step before translating with kumo_translate; produces _cache/annotations in the output folder.",
            json!({
                "input": {"type": "string", "description": "Chapter folder, CBZ/ZIP file or single image (jpg/png/webp)."},
                "output": {"type": "string", "description": "Output folder (default: <name>-kumo next to input)."},
                "force": {"type": "boolean", "description": "Ignore cached annotations and re-run vision AI."}
            }),
            &["input"],
        ),
        tool(
            "kumo_translate",
            "Translate a manga/manhwa chapter (folder of images, CBZ/ZIP or single image) end-to-end: annotate → translate (glossary + translation memory + scene history) → typeset Persian → package PDF/CBZ/pages/long-strip. Returns a JSON report with output paths and timing breakdown, plus logs. Side effects: writes files under the output folder and updates the TM.",
            json!({
                "input": {"type": "string", "description": "Chapter folder, CBZ/ZIP file or single image."},
                "output": {"type": "string", "description": "Output folder (default: <name>-kumo)."},
                "mock": {"type": "boolean", "description": "Offline mode: skip AI translation (needs sidecar/cached annotations)."},
                "translate_only": {"type": "boolean", "description": "Translate bubbles, update cache/TM/report and stop without rendering or packaging (good for reviewing text first; a later run renders from cache)."},
                "force": {"type": "boolean", "description": "Ignore cached annotations/translations."},
                "no_end_page": {"type": "boolean", "description": "Do not append the KUMO end page."},
                "glossary": {"type": "string", "description": "Explicit glossary.toml path (otherwise auto-discovered)."},
                "series": {"type": "string", "description": "Series name for TM/report provenance."},
                "formats": {"type": "string", "description": "Comma list: pdf,cbz,pages,long (default from config; pdf is primary)."},
                "quality": {"type": "string", "enum": ["fast", "balanced", "high", "ultra"], "description": "Translation quality mode: fast=draft, balanced=draft+QA repair (default), high=editor review+QA, ultra=review+critique+2 QA rounds. Costs more AI calls at high/ultra."},
                "bible": {"type": "string", "description": "Explicit story-bible.md path (otherwise auto-discovered like glossary.toml)."}
            }),
            &["input"],
        ),
        tool(
            "kumo_series",
            "Batch-translate every chapter folder / CBZ inside a series folder. Shares the series glossary (glossary.toml in the series root) and TM. Returns per-chapter statuses; failures do not abort remaining chapters.",
            json!({
                "input": {"type": "string", "description": "Series folder containing chapter folders and/or .cbz files."},
                "output": {"type": "string", "description": "Output root folder (default: <series>-kumo)."},
                "mock": {"type": "boolean"},
                "force": {"type": "boolean"},
                "no_end_page": {"type": "boolean"},
                "skip_existing": {"type": "boolean", "description": "Skip chapters whose PDF already exists."},
                "glossary": {"type": "string"},
                "formats": {"type": "string", "description": "Comma list: pdf,cbz,pages,long."},
                "quality": {"type": "string", "enum": ["fast", "balanced", "high", "ultra"], "description": "Translation quality mode."},
                "bible": {"type": "string", "description": "Explicit story-bible.md path."}
            }),
            &["input"],
        ),
        tool(
            "kumo_novel",
            "Translate a light novel / web novel (EPUB, TXT, MD, HTML/XHTML or a folder of text files) into Persian: fluent literary translation with glossary/TM/review, then print-ready A4 PDF, EPUB 3 (embedded Vazirmatn + RTL), Markdown, TXT and optional preview pages. Returns a JSON report.",
            json!({
                "input": {"type": "string", "description": "EPUB/TXT/MD/HTML file or folder of text files."},
                "output": {"type": "string", "description": "Output folder (default: <name>-kumo-fa)."},
                "formats": {"type": "string", "description": "Comma list: pdf,epub,md,txt,pages (default from config)."},
                "mock": {"type": "boolean"},
                "force": {"type": "boolean"},
                "glossary": {"type": "string"},
                "series": {"type": "string"},
                "title": {"type": "string", "description": "Override the book title."},
                "author": {"type": "string", "description": "Override the author."},
                "tone": {"type": "string", "description": "Tone override: colloquial | formal."},
                "quality": {"type": "string", "enum": ["fast", "balanced", "high", "ultra"], "description": "Translation quality mode."},
                "bible": {"type": "string", "description": "Explicit story-bible.md path."}
            }),
            &["input"],
        ),
        tool(
            "kumo_glossary_list",
            "List terms and style rules from a glossary.toml file (default ./glossary.toml). Read-only.",
            json!({"file": {"type": "string", "description": "Path to glossary.toml."}}),
            &[],
        ),
        tool(
            "kumo_glossary_add",
            "Add or update a term in a glossary.toml file (creates it if missing).",
            json!({
                "source": {"type": "string", "description": "Source term (English)."},
                "target": {"type": "string", "description": "Target translation (Persian)."},
                "file": {"type": "string", "description": "Glossary file (default ./glossary.toml)."}
            }),
            &["source", "target"],
        ),
        tool(
            "kumo_glossary_rule",
            "Add a free-form series style rule to a glossary.toml file.",
            json!({
                "rule": {"type": "string", "description": "Style rule sentence, e.g. 'Jin-Woo speaks informally with allies.'"},
                "file": {"type": "string", "description": "Glossary file (default ./glossary.toml)."}
            }),
            &["rule"],
        ),
        tool(
            "kumo_glossary_extract",
            "Use the configured chat model to build/expand a series glossary (names, places, skills, extra rules) from a chapter's annotation cache / sidecar JSON. Run kumo_annotate or kumo_translate --annotations-only first. Uses one AI call.",
            json!({
                "input": {"type": "string", "description": "Chapter folder (or output folder) with _cache/annotations or sidecar JSON."},
                "out": {"type": "string", "description": "Destination glossary.toml (default: inside the input folder)."},
                "force": {"type": "boolean", "description": "Rebuild from scratch instead of merging."}
            }),
            &["input"],
        ),
        tool(
            "kumo_tm_stats",
            "Show translation-memory size, reuse counters and path. Read-only.",
            json!({}),
            &[],
        ),
        tool(
            "kumo_tm_search",
            "Search remembered translations by source or translation text. Read-only.",
            json!({"query": {"type": "string"}, "limit": {"type": "integer", "description": "Max results (default 20)."}}),
            &["query"],
        ),
        tool(
            "kumo_ideas",
            "Mine and rank unfinished ideas from the workspace TODO/IDEAS/NOTES files, source-code TODO/FIXME comments and the pin queue. Read-only.",
            json!({
                "workspace": {"type": "string", "description": "Folder to scan (default from config / current folder)."},
                "limit": {"type": "integer", "description": "Max ideas (default 20)."}
            }),
            &[],
        ),
        tool(
            "kumo_dream_plan",
            "Plan a Dream night without executing anything: returns the top ranked ideas plus suggested scope/plan per idea. Safe dry-run; no files are written.",
            json!({
                "workspace": {"type": "string"},
                "max_tasks": {"type": "integer", "description": "How many ideas to select (default from config)."}
            }),
            &[],
        ),
        tool(
            "kumo_stats",
            "Aggregate manga/manhwa and novel translation history (runs, pages, bubbles, TM hits, timing). Read-only.",
            json!({}),
            &[],
        ),
        tool(
            "kumo_doctor",
            "Run local diagnostics (config, fonts, API connectivity, tools). With ai=true also asks the configured model to debug/interpret the report (one AI call).",
            json!({"ai": {"type": "boolean"}}),
            &[],
        ),
        tool(
            "kumo_ask",
            "Ask KUMO's AI companion a question about configuration, translation quality, Persian typography, bugs or ideas. Optionally attach a text file as context. Uses one AI call.",
            json!({
                "prompt": {"type": "string"},
                "file": {"type": "string", "description": "Optional text/log file to include as context."},
                "language": {"type": "string", "description": "Reply language: en | fa (default: UI language)."}
            }),
            &["prompt"],
        ),
        tool(
            "kumo_qa",
            "Run heuristic translation QA (free, no AI calls) over cached annotations or sidecar JSON files: untranslated lines, missing Persian, missing glossary terms, dropped numbers, leftover English, length anomalies, duplicates. Returns a JSON report with per-line issues. Read-only.",
            json!({
                "input": {"type": "string", "description": "Output folder or directory/file containing annotation caches or sidecar JSON."},
                "glossary": {"type": "string", "description": "Optional explicit glossary.toml (otherwise auto-discovered)."}
            }),
            &["input"],
        ),
        tool(
            "kumo_learn",
            "Learn translations from existing/edited annotation caches, sidecars or novel chapter caches into the persistent translation memory so future runs reuse them without AI calls. Writes ~/.kumo/tm.json.",
            json!({"path": {"type": "string", "description": "Output folder, chapter folder or cache directory to scan."}}),
            &["path"],
        ),
    ]
}

fn cfg_of(server: &McpServer) -> Result<(Config, Lang)> {
    let cfg = Config::load(server.cfg_path.as_deref())?;
    let lang = Lang::parse(server.lang_override.as_deref().unwrap_or(&cfg.language));
    Ok((cfg, lang))
}

fn capture_logs(logs: &Logs) -> Vec<String> {
    logs.take()
}

fn call_tool(server: &McpServer, name: &str, a: &Value) -> Result<(String, bool)> {
    match name {
        "kumo_status" => {
            let (cfg, _) = cfg_of(server)?;
            let hist = pipeline::load_history();
            let nh = novel::load_novel_history();
            let mut tm = TranslationMemory::open_default();
            let (entries, uses, series) = tm.stats();
            let _ = &mut tm;
            let v = json!({
                "version": env!("CARGO_PKG_VERSION"),
                "config_path": Config::resolve_path(server.cfg_path.as_deref()).display().to_string(),
                "language": cfg.language,
                "target_language": cfg.target_language,
                "has_api_key": !cfg.ai.api_key.trim().is_empty(),
                "base_url": cfg.ai.base_url,
                "model": cfg.ai.model,
                "vision_model": cfg.ai.vision_model,
                "glossary_terms": cfg.style.glossary.len(),
                "extra_rules": cfg.style.extra_rules.len(),
                "style": {"tone": cfg.style.tone, "review": cfg.style.review, "auto_shorten": cfg.style.auto_shorten, "quality": cfg.style.quality},
                "output_formats": cfg.output.formats,
                "novel": {"formats": cfg.novel.formats, "page_width": cfg.novel.page_width, "page_height": cfg.novel.page_height},
                "dream_workspace": cfg.dream.workspace,
                "translation_memory": {"entries": entries, "uses": uses, "series": series},
                "history": {"runs": hist.len(), "pages": hist.iter().map(|r| r.pages).sum::<usize>(), "bubbles": hist.iter().map(|r| r.bubbles).sum::<usize>()},
                "novel_history": {"runs": nh.len(), "pages": nh.iter().map(|r| r.pages).sum::<usize>()},
            });
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_annotate" => {
            let (cfg, lang) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            let logs = Logs::new();
            let log = |m: &str| logs.push(m);
            let mut opts = base_translate_opts(&input, a, &cfg)?;
            opts.annotations_only = true;
            opts.formats = None;
            let _ = pipeline::run_translate_with_log(&cfg, opts, lang, &log)?;
            let out_dir = default_translate_out(a, &input);
            let v = json!({
                "ok": true,
                "annotations_dir": Path::new(&out_dir).join("_cache").join("annotations").display().to_string(),
                "logs": capture_logs(&logs)
            });
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_translate" => {
            let (cfg, lang) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            let logs = Logs::new();
            let log = |m: &str| logs.push(m);
            let opts = base_translate_opts(&input, a, &cfg)?;
            let rec = pipeline::run_translate_with_log(&cfg, opts, lang, &log)?;
            let out_dir = default_translate_out(a, &input);
            let report_path = Path::new(&out_dir).join("kumo-report.json");
            let mut v = json!({
                "ok": true,
                "output": out_dir,
                "report_path": report_path.display().to_string(),
                "logs": capture_logs(&logs)
            });
            if let Some(r) = rec {
                v["report"] = serde_json::to_value(&r)?;
            } else {
                v["annotations_only"] = Value::Bool(true);
            }
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_series" => {
            let (cfg, lang) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            if !Path::new(&input).is_dir() {
                return Err(anyhow!("input must be an existing series folder: {input}"));
            }
            let logs = Logs::new();
            let log = |m: &str| logs.push(m);
            let opts = SeriesOptions {
                input: PathBuf::from(&input),
                output: arg_str(a, "output").map(PathBuf::from),
                mock: arg_bool(a, "mock"),
                force: arg_bool(a, "force"),
                no_end_page: arg_bool(a, "no_end_page"),
                skip_existing: arg_bool(a, "skip_existing"),
                glossary: arg_str(a, "glossary").map(PathBuf::from),
                formats: arg_formats(a, "formats"),
                json: false,
                quality: arg_str(a, "quality"),
                bible: arg_str(a, "bible").map(PathBuf::from),
            };
            let summary = pipeline::run_series_with_log(&cfg, opts, lang, &log)?;
            let v = json!({
                "ok": summary.failed == 0,
                "summary": summary,
                "logs": capture_logs(&logs)
            });
            Ok((serde_json::to_string_pretty(&v)?, summary.failed > 0))
        }
        "kumo_novel" => {
            let (cfg, _) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            let logs = Logs::new();
            let log = |m: &str| logs.push(m);
            let opts = NovelOptions {
                input: PathBuf::from(&input),
                output: arg_str(a, "output").map(PathBuf::from),
                formats: arg_formats(a, "formats"),
                mock: arg_bool(a, "mock"),
                force: arg_bool(a, "force"),
                glossary: arg_str(a, "glossary").map(PathBuf::from),
                series: arg_str(a, "series"),
                title: arg_str(a, "title"),
                author: arg_str(a, "author"),
                tone: arg_str(a, "tone"),
                json: false,
                quality: arg_str(a, "quality"),
                bible: arg_str(a, "bible").map(PathBuf::from),
            };
            let rec = novel::run_novel_with_log(&cfg, opts, &log)?;
            let v = json!({
                "ok": true,
                "report": rec,
                "logs": capture_logs(&logs)
            });
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_glossary_list" => {
            let file = arg_str(a, "file").unwrap_or_else(|| "glossary.toml".into());
            let g = GlossaryFile::load(Path::new(&file))?;
            Ok((
                serde_json::to_string_pretty(&json!({"file": file, "glossary": g}))?,
                false,
            ))
        }
        "kumo_glossary_add" => {
            let file = arg_str(a, "file").unwrap_or_else(|| "glossary.toml".into());
            let src =
                arg_str(a, "source").ok_or_else(|| anyhow!("missing required argument: source"))?;
            let dst =
                arg_str(a, "target").ok_or_else(|| anyhow!("missing required argument: target"))?;
            let path = Path::new(&file);
            let mut g = if path.is_file() {
                GlossaryFile::load(path)?
            } else {
                GlossaryFile::default()
            };
            g.terms.insert(src.clone(), dst.clone());
            g.save(path)?;
            Ok((
                serde_json::to_string_pretty(
                    &json!({"ok": true, "file": file, "source": src, "target": dst, "terms": g.terms.len()}),
                )?,
                false,
            ))
        }
        "kumo_glossary_rule" => {
            let file = arg_str(a, "file").unwrap_or_else(|| "glossary.toml".into());
            let rule =
                arg_str(a, "rule").ok_or_else(|| anyhow!("missing required argument: rule"))?;
            let path = Path::new(&file);
            let mut g = if path.is_file() {
                GlossaryFile::load(path)?
            } else {
                GlossaryFile::default()
            };
            if !g.extra_rules.iter().any(|r| r == &rule) {
                g.extra_rules.push(rule.clone());
            }
            g.save(path)?;
            Ok((
                serde_json::to_string_pretty(
                    &json!({"ok": true, "file": file, "rule": rule, "rules": g.extra_rules.len()}),
                )?,
                false,
            ))
        }
        "kumo_glossary_extract" => {
            let (cfg, _) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            let in_path = Path::new(&input);
            if !in_path.exists() {
                return Err(anyhow!("input not found: {input}"));
            }
            let texts = pipeline::collect_source_texts(in_path)?;
            if texts.is_empty() {
                return Err(anyhow!(
                    "no annotations found in {input}; run kumo_annotate or kumo_translate with annotations_only first"
                ));
            }
            let out = arg_str(a, "out").map(PathBuf::from).unwrap_or_else(|| {
                let base = if in_path.is_dir() {
                    in_path.to_path_buf()
                } else {
                    in_path
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."))
                };
                base.join("glossary.toml")
            });
            let existing = if out.is_file() && !arg_bool(a, "force") {
                GlossaryFile::load(&out)?
            } else {
                GlossaryFile::default()
            };
            let series = if !existing.series.trim().is_empty() {
                existing.series.clone()
            } else {
                in_path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "series".into())
            };
            let built = glossary::extract_from_texts(&cfg, &texts, &existing, &series)?;
            built.save(&out)?;
            Ok((
                serde_json::to_string_pretty(&json!({
                    "ok": true, "out": out.display().to_string(), "terms": built.terms.len(), "extra_rules": built.extra_rules.len(), "glossary": built
                }))?,
                false,
            ))
        }
        "kumo_tm_stats" => {
            let tm = TranslationMemory::open_default();
            let (entries, uses, series) = tm.stats();
            Ok((
                serde_json::to_string_pretty(&json!({
                    "path": tm.path().display().to_string(), "entries": entries, "uses": uses, "series": series
                }))?,
                false,
            ))
        }
        "kumo_tm_search" => {
            let query =
                arg_str(a, "query").ok_or_else(|| anyhow!("missing required argument: query"))?;
            let tm = TranslationMemory::open_default();
            let limit = arg_u64(a, "limit").unwrap_or(20).clamp(1, 100) as usize;
            let hits: Vec<Value> = tm::search(&tm, &query, limit)
                .into_iter()
                .map(|e| json!({"source": e.source, "translation": e.translation, "kind": e.kind, "target": e.target, "count": e.count, "series": e.series}))
                .collect();
            Ok((
                serde_json::to_string_pretty(
                    &json!({"query": query, "count": hits.len(), "hits": hits}),
                )?,
                false,
            ))
        }
        "kumo_ideas" => {
            let (cfg, _) = cfg_of(server)?;
            let ws = arg_str(a, "workspace");
            let limit = arg_u64(a, "limit").unwrap_or(20).clamp(1, 80) as usize;
            let ideas = dream::mine_ideas(&cfg, ws.as_deref());
            let total = ideas.len();
            let list: Vec<_> = ideas.into_iter().take(limit).collect();
            Ok((
                serde_json::to_string_pretty(&json!({"total": total, "ideas": list}))?,
                false,
            ))
        }
        "kumo_dream_plan" => {
            let (cfg, _) = cfg_of(server)?;
            let ws = arg_str(a, "workspace");
            let max = arg_u64(a, "max_tasks")
                .map(|n| n.clamp(1, 12) as usize)
                .unwrap_or(cfg.dream.max_tasks.max(1));
            let ideas = dream::mine_ideas(&cfg, ws.as_deref());
            let selected: Vec<Value> = ideas
                .iter()
                .take(max)
                .enumerate()
                .map(|(i, idea)| {
                    json!({
                        "rank": i + 1,
                        "title": idea.title,
                        "source": idea.source,
                        "score": idea.score,
                        "why": format!("Mined from {} (score {})", idea.source, idea.score),
                        "suggested_plan": [
                            "Inspect the relevant files and confirm the scope.",
                            "Implement the smallest coherent change that fulfils the idea.",
                            "Add or update tests and run the project test suite.",
                            "Document the change in NOTES.md; commit locally (never push)."
                        ]
                    })
                })
                .collect();
            Ok((
                serde_json::to_string_pretty(&json!({
                    "dry_run": true,
                    "ideas_found": ideas.len(),
                    "selected": selected,
                    "note": "Use `kumo dream` CLI to generate SPEC.md/PROMPT.md and optionally run an agent with git checkpoints."
                }))?,
                false,
            ))
        }
        "kumo_stats" => {
            let hist = pipeline::load_history();
            let nh = novel::load_novel_history();
            let v = json!({
                "manga": {
                    "runs": hist.len(),
                    "pages": hist.iter().map(|r| r.pages).sum::<usize>(),
                    "bubbles": hist.iter().map(|r| r.bubbles).sum::<usize>(),
                    "translated": hist.iter().map(|r| r.translated).sum::<usize>(),
                    "tm_hits": hist.iter().map(|r| r.tm_hits).sum::<usize>(),
                    "shortened": hist.iter().map(|r| r.shortened).sum::<usize>(),
                    "total_seconds": hist.iter().map(|r| r.duration_secs).sum::<f64>(),
                    "history": hist
                },
                "novel": {
                    "runs": nh.len(),
                    "chapters": nh.iter().map(|r| r.chapters).sum::<usize>(),
                    "paragraphs": nh.iter().map(|r| r.paragraphs).sum::<usize>(),
                    "pages": nh.iter().map(|r| r.pages).sum::<usize>(),
                    "total_seconds": nh.iter().map(|r| r.duration_secs).sum::<f64>(),
                    "history": nh
                }
            });
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_doctor" => {
            let (cfg, lang) = cfg_of(server)?;
            let report = collect_report(&cfg, lang, server.cfg_path.as_deref());
            let mut v = json!({"report": report, "ai": Value::Null, "ai_error": Value::Null});
            if arg_bool(a, "ai") {
                if cfg.ai.api_key.trim().is_empty() {
                    v["ai_error"] = Value::String("no API key configured".into());
                } else if let Ok(client) = AiClient::from_config(&cfg, false) {
                    let lang_name = if lang.is_fa() { "Persian" } else { "English" };
                    let system = format!("You are KUMO's AI debugging companion. Analyze this diagnostics report and give concise, practical next steps in {lang_name}. Never invent secrets or API keys.");
                    match client.chat(&[msg_system(&system), msg_user(&report)]) {
                        Ok(r) => v["ai"] = Value::String(r),
                        Err(e) => v["ai_error"] = Value::String(e.to_string()),
                    }
                }
            }
            Ok((serde_json::to_string_pretty(&v)?, false))
        }
        "kumo_ask" => {
            let (cfg, lang) = cfg_of(server)?;
            let prompt =
                arg_str(a, "prompt").ok_or_else(|| anyhow!("missing required argument: prompt"))?;
            let mut text = prompt;
            if let Some(f) = arg_str(a, "file") {
                let content =
                    std::fs::read_to_string(&f).map_err(|e| anyhow!("reading {f}: {e}"))?;
                text.push_str("\n\n--- context file: ");
                text.push_str(&f);
                text.push_str(" ---\n");
                text.push_str(&content);
            }
            let client = AiClient::from_config(&cfg, false).map_err(|e| anyhow!("{e}"))?;
            let reply_lang = arg_str(a, "language")
                .map(|s| Lang::parse(&s))
                .unwrap_or(lang);
            let lang_name = if reply_lang.is_fa() {
                "Persian"
            } else {
                "English"
            };
            let system = format!("You are KUMO Assistant, the AI companion inside the KUMO manga/manhwa/novel translation studio. Answer clearly and practically in {lang_name}. You can help with configuration, translation quality, Persian typography, debugging and development ideas.");
            let reply = client.chat(&[msg_system(&system), msg_user(&text)])?;
            Ok((
                serde_json::to_string_pretty(&json!({"reply": reply.trim()}))?,
                false,
            ))
        }
        "kumo_qa" => {
            let (cfg, _) = cfg_of(server)?;
            let input =
                arg_str(a, "input").ok_or_else(|| anyhow!("missing required argument: input"))?;
            let gp = arg_str(a, "glossary").map(PathBuf::from);
            let report = qa::check_path(&cfg, Path::new(&input), gp.as_deref())?;
            Ok((serde_json::to_string_pretty(&report)?, false))
        }
        "kumo_learn" => {
            let (cfg, _) = cfg_of(server)?;
            let path =
                arg_str(a, "path").ok_or_else(|| anyhow!("missing required argument: path"))?;
            let rep = learn::learn_from_path(&cfg, Path::new(&path))?;
            Ok((serde_json::to_string_pretty(&rep)?, false))
        }
        other => Err(anyhow!("unknown tool: {other}")),
    }
}

fn base_translate_opts(input: &str, a: &Value, cfg: &Config) -> Result<TranslateOptions> {
    // validate formats early so agents get a clear error instead of a late failure
    if let Some(f) = arg_formats(a, "formats") {
        pipeline::normalize_formats(&f)?;
    }
    let _ = cfg;
    Ok(TranslateOptions {
        input: PathBuf::from(input),
        output: arg_str(a, "output").map(PathBuf::from),
        mock: arg_bool(a, "mock"),
        force: arg_bool(a, "force"),
        no_end_page: arg_bool(a, "no_end_page"),
        annotations_only: arg_bool(a, "annotations_only"),
        glossary: arg_str(a, "glossary").map(PathBuf::from),
        series: arg_str(a, "series"),
        formats: arg_formats(a, "formats"),
        json: false,
        quality: arg_str(a, "quality"),
        bible: arg_str(a, "bible").map(PathBuf::from),
        translate_only: arg_bool(a, "translate_only"),
    })
}

fn default_translate_out(a: &Value, input: &str) -> String {
    if let Some(o) = arg_str(a, "output") {
        return o;
    }
    pipeline::default_output(Path::new(input))
        .display()
        .to_string()
}

/// Handle one JSON-RPC message. Returns `None` for notifications (no response allowed).
pub fn handle_message(server: &McpServer, msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    // notifications (initialized, cancelled, ...) have no id and never get a reply
    let id = msg.get("id").cloned()?;
    let response = match method {
        "initialize" => {
            let proto = msg
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05");
            json!({
                "protocolVersion": proto,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "kumo", "title": "KUMO Studio", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "KUMO is a local AI manga/manhwa/novel translation studio. Typical flow: kumo_status → kumo_annotate (cheap OCR/vision) → kumo_glossary_extract/add → kumo_translate (PDF/CBZ/pages/long strip) or kumo_novel (PDF/EPUB/MD/TXT). Use kumo_tm_search/stats to reuse past translations and kumo_stats to inspect history."
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_defs()}),
        "tools/call" => {
            let name = msg
                .pointer("/params/name")
                .and_then(|n| n.as_str())
                .unwrap_or("");
            let args = msg
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(server, name, &args) {
                Ok((text, is_error)) => json!({
                    "content": [{"type": "text", "text": text}],
                    "isError": is_error
                }),
                Err(e) => json!({
                    "content": [{"type": "text", "text": format!("{:#}", e)}],
                    "isError": true
                }),
            }
        }
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("method not found: {other}")}
            }));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": response}))
}

/// Run the MCP stdio server until stdin closes.
pub fn run_mcp(cfg_path: Option<String>, lang_override: Option<String>) -> Result<()> {
    let server = McpServer {
        cfg_path,
        lang_override,
    };
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    for line in stdin.lock().lines() {
        let line = line?;
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(t) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}});
                writeln!(out, "{}", err)?;
                out.flush()?;
                continue;
            }
        };
        if let Some(arr) = msg.as_array() {
            for m in arr {
                if let Some(resp) = handle_message(&server, m) {
                    writeln!(out, "{}", resp)?;
                }
            }
        } else if let Some(resp) = handle_message(&server, &msg) {
            writeln!(out, "{}", resp)?;
        }
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> McpServer {
        McpServer {
            cfg_path: None,
            lang_override: None,
        }
    }

    #[test]
    fn protocol_initialize_list_and_errors() {
        let s = server();
        let init = handle_message(
            &s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(init["result"]["serverInfo"]["name"], "kumo");
        // notifications produce no response
        assert!(handle_message(
            &s,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none());
        let list =
            handle_message(&s, &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 14);
        let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
        for expected in [
            "kumo_status",
            "kumo_translate",
            "kumo_novel",
            "kumo_series",
            "kumo_tm_search",
            "kumo_dream_plan",
            "kumo_qa",
            "kumo_learn",
        ] {
            assert!(names.contains(&expected), "missing tool {expected}");
        }
        // every tool has an object schema
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(t["description"].as_str().unwrap().len() > 30);
        }
        let ping = handle_message(&s, &json!({"jsonrpc":"2.0","id":3,"method":"ping"})).unwrap();
        assert_eq!(ping["result"], json!({}));
        let bad = handle_message(&s, &json!({"jsonrpc":"2.0","id":4,"method":"nope"})).unwrap();
        assert_eq!(bad["error"]["code"], -32601);
        let unknown = handle_message(
            &s,
            &json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}),
        )
        .unwrap();
        assert_eq!(unknown["result"]["isError"], true);
        assert!(unknown["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }
}
