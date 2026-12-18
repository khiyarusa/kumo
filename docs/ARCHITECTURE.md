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
| `main.rs` | clap CLI, command dispatch (`translate`, `series`, `glossary`, `tm`, `stats`, `dream`, `ui`, ...), global `--config` / `--lang` flags |
| `config.rs` | `~/.kumo/config.toml` / `$KUMO_HOME`, env overrides, `load_disk` (no env) for safe dashboard saves, redacted JSON view |
| `i18n.rs` | English/Persian message table |
| `ai.rs` | OpenAI-compatible `/chat/completions` client (ureq + rustls), retries/backoff, vision messages, tolerant JSON extraction |
| `model.rs` | `Bubble`, annotation parsing, style classifier |
| `annotate.rs` | vision page slicing, coordinate merging/dedupe, corrective retries for malformed vision replies, sidecar loading, demo page generator |
| `glossary.rs` | `glossary.toml` load/save/discovery/merge, AI glossary extraction and safe JSON parsing |
| `tm.rs` | persistent translation memory: normalised exact lookup, bounded fuzzy lookup, reuse counters, atomic JSON persistence |
| `translate.rs` | KUMO Persian scanlation prompt, tone, glossary, page history, batched translation with corrective retry, review pass, auto-shorten pass, offline mock |
| `text.rs` | cosmic-text shaping/layout/rasterisation for Persian/Arabic, bundled fonts, binary-search auto-fit with overflow reporting |
| `render.rs` | dominant-colour analysis, stroke diffusion inpaint, glass plates, styling, overflow indices, procedural aura end page |
| `pdf.rs` | JPEG encoding, streaming minimal PDF writer with long-page splitting + UTF-16 metadata, CBZ writer with `ComicInfo.xml` |
| `util.rs` | atomic temp-file writes, whitespace normalisation, XML escaping |
| `pipeline.rs` | chapter/series orchestration, caching, glossary + TM integration, auto-shorten re-render, report/history, offline demo |
| `doctor.rs` | diagnostics + optional AI debugging companion |
| `dream.rs` | note/code TODO mining, AI/local task picker, spec/plan/prompt files, sanitized external agent runner with timeout and local git checkpoints, morning report |
| `ui.rs` | threaded `tiny_http` dashboard API, job spawning/log polling/cancel, preview & download serving, settings/glossary editors, embedded bilingual HTML |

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
