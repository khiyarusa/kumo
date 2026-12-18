# KUMO Architecture

KUMO is a single-binary Rust application with no background daemons and no browser runtime. Everything is local except calls to the OpenAI-compatible API you configure.

```
input (folder / CBZ / image)
        │
        ▼
┌──────────────────┐    ┌──────────────────────────────┐
│ page loader      │───▶│ annotations                  │
│ pipeline.rs      │    │ cache / sidecar JSON /       │
│                  │    │ vision AI (slice+merge+retry)│
└──────────────────┘    └──────────────┬───────────────┘
                                       ▼
                        ┌──────────────────────────────┐
                        │ translate.rs                 │
                        │ glossary + history + TM      │
                        │ batches + corrective retries │
                        │ optional review + auto-shorten│
                        └──────────────┬───────────────┘
                                       ▼
┌──────────────────┐    ┌──────────────────────────────┐
│ render.rs        │◀───│ model::Bubble                │
│ clean + plates   │    └──────────────────────────────┘
│ cosmic-text fit  │
└─────────┬────────┘
          ▼
┌──────────────────┐    ┌──────────────────────────────┐
│ pdf.rs           │───▶│ pages/*.jpg                  │
│ PDF + CBZ + XML  │    │ <chapter>-fa.pdf             │
└──────────────────┘    │ <chapter>-fa.cbz             │
                        │ kumo-report.json             │
                        └──────────────────────────────┘
```

## Modules

| Module | Responsibility |
| --- | --- |
| `main.rs` | clap CLI, command dispatch (`translate`, `series`, `novel`, `glossary`, `tm`, `stats`, `dream`, `ui`, `studio`, `mcp`, ...), optional subcommand → interactive menu, global `--config` / `--lang` flags |
| `config.rs` | `~/.kumo/config.toml` / `$KUMO_HOME`, env overrides, `load_disk` (no env) for safe dashboard saves, redacted JSON view |
| `i18n.rs` | English/Persian message table |
| `ai.rs` | OpenAI-compatible `/chat/completions` client (ureq + rustls), retries/backoff, vision messages, tolerant JSON extraction |
| `model.rs` | `Bubble`, annotation parsing, style classifier |
| `annotate.rs` | vision page slicing, coordinate merging/dedupe, corrective retries for malformed vision replies, sidecar loading, demo page generator |
| `glossary.rs` | `glossary.toml` load/save/discovery/merge, AI glossary extraction (with retry & compact-output fallback), `story-bible.md` discovery and AI bible extraction |
| `tm.rs` | persistent translation memory: normalised exact lookup, bounded fuzzy lookup, reuse counters, atomic JSON persistence |
| `translate.rs` | KUMO Persian scanlation prompt (fidelity-first, register/contractions, shorthand), story bible & look-ahead context, batched translation with corrective retry + recursive batch halving, fidelity audit, editor review, ultra critique/revise, QA repair orchestration, Persian orthography polish, auto-shorten, offline mock |
| `qa.rs` | Heuristic QA checks (untranslated, glossary missing, numbers missing, retained English, length ratio, duplicates), path-level QA reports for `kumo qa` / MCP |
| `learn.rs` | Learn source/translation pairs from edited annotation caches, sidecars and novel chapter caches into the translation memory |
| `text.rs` | cosmic-text shaping/layout/rasterisation for Persian/Arabic, bundled fonts, binary-search auto-fit with overflow reporting |
| `render.rs` | dominant-colour analysis, stroke diffusion inpaint, glass plates, styling, overflow indices, procedural aura end page |
| `pdf.rs` | JPEG encoding, streaming minimal PDF writer with long-page splitting + UTF-16 metadata, CBZ writer with `ComicInfo.xml` |
| `novel.rs` | light-novel/web-novel pipeline: EPUB/TXT/MD/HTML/folder readers, chapter & paragraph splitting, literary prompt batching with batch-halving fallback, batch title translation, resumable chapter cache, A4 PDF typesetting (cover, headings, headers/footers), EPUB 3 builder, MD/TXT export |
| `mcp.rs` | stdio Model Context Protocol server (JSON-RPC 2.0) with 18 tools, JSON Schemas, captured logs, structured JSON results |
| `tui.rs` | friendly interactive menu for no-argument launches (ANSI colours when supported, bilingual EN/FA) |
| `util.rs` | atomic temp-file writes, natural sort, junk-file filter, whitespace normalisation, XML/HTML escaping |
| `pipeline.rs` | chapter/series orchestration, caching, glossary + TM integration, auto-shorten re-render, output formats (pdf/cbz/pages/long strip), natural page ordering/junk filtering, timing, report/history, offline demo |
| `doctor.rs` | diagnostics + optional AI debugging companion |
| `dream.rs` | note/code TODO mining, AI/local task picker, spec/plan/prompt files, sanitized external agent runner with timeout and local git checkpoints, morning report |
| `ui.rs` | threaded `tiny_http` dashboard API, job spawning (translate/novel/demo/dream)/log polling/cancel, preview & download serving (PDF/EPUB/CBZ/MD/TXT/long strips), settings/glossary editors, translation editor endpoints (load/save caches + teach TM), native file pickers, reveal-output-folder, embedded bilingual HTML |

## Request & data flow

- **Annotations:** cache (`<output>/_cache/annotations/<stem>.annotations.json`) → sidecar JSON → vision AI. `--force` ignores the cache. Vision slices overlap by a safety margin; bubbles are mapped back to full-page 0..1000 coordinates and deduplicated by text+overlap+centroid distance.
- **Translation:** bubbles lacking a translation first consult the TM (exact, then conservative fuzzy for the same kind and target language). Remaining bubbles are translated in batches of 60 with the glossary, extra rules and a short history of earlier pages. Invalid replies (wrong count/shape) are shown back to the model with the exact error for up to two corrective retries. Successful translations feed both page history and the TM.
- **Fit feedback loop:** `render_page` reports bubbles that still overflow at the minimum font size. If `style.auto_shorten` is on, the pipeline asks AI once for shorter phrasing, updates the cache, and re-renders that page from the untouched original image so cleanup and plates are never applied twice.
- **Rendering:** speech/shout text is cleaned with a local blurred-background stroke mask and diffusion inpaint (bubble outlines preserved). Plates (narration/thought/SFX) first clean the original lettering, then draw the translucent glass plate. Text is shaped with cosmic-text, auto-fitted, centred RTL-aware, and coloured by measured background luminance.
- **Packaging:** PDF pages are streamed to a temp file and atomically renamed; pages taller than 12,000 pt are split across PDF pages. `cfg.render.max_width` caps the PDF page width. CBZ embeds `ComicInfo.xml` first and stores pages with original names. Long webtoon pages stay intact as a single image inside both formats.
- **Series:** `run_series` walks up to 3 levels deep, finds folders that directly contain images and `.cbz/.zip` files (ignoring `target`, `node_modules`, build and output folders), translates each into `<output>/<relative-name>/`, can skip existing PDFs, and reports failures at the end without aborting remaining chapters.

## Concurrency & reliability

- CLI translation is sequential per chapter (predictable ordering and translation history); each page is cached after annotation/translation and after auto-shortening, so runs are resumable.
- The TM is saved best-effort after every page; config, cache JSON, TM, PDF and CBZ writes are atomic (temp file + rename) to survive interruptions.
- `kumo ui` serves every request on its own thread, so slow `/api/ask` or `/api/doctor --ai` calls never block job polling or the UI. Jobs run as child `kumo` processes with logs in `~/.kumo/jobs/`; cancelling kills the child.

## Design decisions

- **Why no bundled OCR model?** A high-quality multilingual manga OCR + bubble detector would add tens to hundreds of MB and platform-specific builds. KUMO instead supports (a) any vision-capable LLM through the same OpenAI-compatible endpoint, and (b) sidecar JSON annotations from any OCR or manual pass, keeping the binary small and quality high.
- **Why custom PDF writer?** Webtoon pages can be 10,000+ px tall. The writer embeds JPEGs as DCTDecode XObjects and splits strips longer than 12,000 pt into sequential pages, avoiding heavy dependencies.
- **Why cosmic-text?** It provides pure-Rust bidi + complex shaping (rustybuzz/HarfBuzz shaping inside) so Persian joins, ZWNJ and Nastaliq work without system libraries on both Linux and Windows.
- **Why translation memory separate from the cache?** The page cache stores everything for one chapter (including manual/sidecar translations); the TM stores approved translations globally keyed by source text so new chapters benefit immediately and repeated lines never cost tokens. Mock mode never pollutes it.
- **Why `load_disk`?** Env vars such as `KUMO_API_KEY` should stay ephemeral. Saving settings from the dashboard starts from the on-disk file so an env-only key is never written into `config.toml`.

## Output layout

```
<output>/
  _cache/annotations/<stem>.annotations.json   # translated bubble cache (resumable)
  pages/001_<stem>.jpg
  pages/zzz_kumo_end.jpg
  <chapter>-fa.pdf
  <chapter>-fa.cbz
  kumo-report.json
```

## v0.3 additions

- **Output formats** — `normalize_formats` accepts `pdf, cbz, pages, long` (and `all`). The pipeline keeps rendered pages in memory as `JpegPage`s; `pages` writes JPGs, `pdf`/`cbz` package them (CBZ adds the end page), and `long` merges chapter pages vertically with `export_long_strip` (widths normalised to the widest page, parts split at 40,000 px, end page excluded).
- **No full-page clone for auto-shorten** — the rendered RGBA page is moved into `render_page`; if overflow requires another pass the original is reloaded from disk. Up to two shortening rounds are attempted.
- **Rotated bubbles** — `Bubble.rotation` (degrees, ±45) drives rotated text layers and rotated glass plates. A transparent layer is rendered at the bubble size, bilinearly rotated with premultiplied alpha, and blended into the page; plate and text share the same centre.
- **Contrast halo** — `region_busy` samples the cleaned region: when more than ~22% of pixels differ strongly from the dominant paper colour, non-plate text gets a thin contrasting halo (dark halo for light text, light halo for dark text).
- **Inpaint performance** — diffusion iterates only over masked pixels using two reusable buffers instead of cloning the full crop each pass; memory and allocations are bounded by the crop, not the page.
- **Novel pipeline** — `novel.rs` is fully independent of the manga pipeline except for shared TM, glossary, AI client, text engine, JPEG/PDF writer and Config. Rendering uses `TextEngine::measure_prose` + `draw_prose_at` with RTL-aware alignment; a paragraph taller than the column is split at a word boundary, and page breaks happen between paragraphs. EPUB 3 writes `mimetype` first (stored), then container/OPF/nav/NCX/XHTML/CSS/fonts; cover JPEG doubles as `cover-image`.
- **MCP** — `pipeline::run_translate_with_log`, `run_series_with_log` and `novel::run_novel_with_log` accept a log sink. The MCP server passes a capturing closure (RefCell buffer), never prints to stdout, and returns `{ok, report, logs}` JSON text with `isError` for failures. CLI wrappers print logs to stdout (or stderr with `--json`).
- **Native pickers & folder reveal** — `/api/pick` invokes PowerShell `System.Windows.Forms` dialogs on Windows, `osascript` on macOS, `zenity`/`kdialog` on Linux; `/api/jobs/open` spawns `explorer`/`open`/`xdg-open` only for tracked job output folders.

## v0.4 quality pipeline

```
pages ──► cache / sidecar / vision
             │
             ▼
  story-bible.md + glossary.toml + look-ahead + history
             │
             ▼
   draft (fidelity-first prompt, batch halving, corrective retry)
             │
      ┌──────┴───────── high/ultra ─────────┐
      ▼                                     ▼
 fidelity audit (meaning)          editor review (style)
      └──────────────┬──────────────────────┘
                     ▼ ultra
             critique & revise
                     ▼ balanced+
        QA heuristics ──► targeted repair (1–2 rounds)
                     ▼
          polish_fa + TM/cache update
                     ▼
        render (overflow → shorten → re-render)
```

- `TranslateCtx` carries mock flag, TM, history, series, quality mode, bible text, look-ahead lines and the log sink, keeping `translate_bubbles` signature stable for pipeline/tests.
- QA runs purely in Rust (deterministic, free); only flagged lines are sent to the QA Fixer, which is told each exact problem (e.g. missing glossary term, dropped number, overlong line, duplicate). Reports record `quality_mode` and `qa_remaining`.
- `--translate-only` stops after the cache/report; rendering later reuses the cached polished translation without AI calls.
- Novel pipeline (`novel.rs`) shares the same quality modes, story bible, look-ahead, Persian polish, QA repair for paragraphs, retry/compaction for glossary & bible extraction.
- Ultra-tall rendered pages (>65,000 px) are split into JPEG-safe sheets (≤60,000 px) before encoding; `--formats long` merges them back.

## v0.5 reliability, agent & human-in-the-loop additions

- **Parallel vision prefetch** in `pipeline.rs`: before the page loop, pages lacking cache and sidecar are queued to `ai.vision_concurrency` worker threads (scoped threads, `Mutex<VecDeque>` queue, per-page buffered logs replayed in order). Annotation errors propagate per page exactly as before; `annotate_secs` includes prefetch time.
- **Recursive slice fallback** in `annotate.rs`: `analyze_slice` retries corrective JSON turns; on persistent failure a slice taller than 1,400 px is split at the midpoint with overlap and each half is analyzed (depth ≤ 2), merging duplicates. `map_slice_bubbles` and `sanitize_bubbles` guarantee valid, full-page boxes.
- **Back-translation verification** in `translate.rs` (ultra, non-English targets): two low-temperature calls — literal back-translation then drift comparison with source and corrected Persian for flagged lines.
- **PDF bookmarks / outlines** in `pdf.rs`: `write_pdf_refs_bookmarks` records the first sheet object per input page, emits Unicode `/Title` outline items with `/Dest` links, root `/Outlines`, and `/PageMode /UseOutlines` in the catalog. Novel rendering returns `(pages, bookmarks)`; chapter starts become bookmarks.
- **Zero-copy CBZ** (`write_cbz_refs`): pipeline/demo borrow JPEG buffers directly; no second clone table.
- **Learning & editor**: `learn::learn_from_path` scans annotation caches (raw JSON items, no bbox requirement) and novel caches, upserting into the TM. UI `/api/editor/load` returns raw cache bubbles; `/api/editor/save` verifies source text before replacing `translated`, writes caches atomically and inserts edits into the TM.
- **Sanitizer** (`model::sanitize_bubbles`) runs on every parse (vision, sidecar, cache): reversed/clamped boxes, degenerate drops, rotation clamp, kind normalisation, skip removal.
