# KUMO Architecture

KUMO is a single-binary Rust application with no background daemons and no browser runtime. Everything is local except calls to the OpenAI-compatible API you configure.

```
input (folder / CBZ / image)
        │
        ▼
┌──────────────────┐    ┌─────────────────────┐
│ page loader      │───▶│ annotations         │
│ pipeline.rs      │    │ sidecar JSON / cache│
└──────────────────┘    │ or vision AI (slice │
                        │ + merge + dedupe)   │
                        └─────────┬───────────┘
                                  ▼
                        ┌─────────────────────┐
                        │ translate.rs        │  style guide + glossary
                        │ batches of bubbles  │  optional review pass
                        └─────────┬───────────┘
                                  ▼
┌──────────────────┐    ┌─────────────────────┐
│ render.rs        │◀───│ model::Bubble       │
│ clean + plates   │    └─────────────────────┘
│ cosmic-text fit  │
└─────────┬────────┘
          ▼
┌──────────────────┐    ┌─────────────────────┐
│ pdf.rs           │───▶│ pages/*.jpg         │
│ custom PDF + CBZ │    │ <chapter>-fa.pdf    │
└──────────────────┘    │ <chapter>-fa.cbz    │
                        └─────────────────────┘
```

## Modules

| Module | Responsibility |
| --- | --- |
| `main.rs` | clap CLI, command dispatch, global `--config` / `--lang` flags |
| `config.rs` | `~/.kumo/config.toml` / `$KUMO_HOME`, env overrides, redacted JSON view |
| `i18n.rs` | English/Persian message table |
| `ai.rs` | OpenAI-compatible `/chat/completions` client (ureq + rustls), retries, vision messages, tolerant JSON extraction |
| `model.rs` | `Bubble`, annotation parsing, style classifier |
| `annotate.rs` | vision page slicing, coordinate merging/dedupe, sidecar loading, demo page generator |
| `translate.rs` | KUMO Persian scanlation prompt, glossary, batched translation, optional review pass, offline mock |
| `text.rs` | cosmic-text shaping/layout/rasterisation for Persian/Arabic, bundled fonts, auto-fit |
| `render.rs` | dominant-colour cleanup, stroke diffusion inpaint, glass plates, styling, procedural aura end page |
| `pdf.rs` | JPEG encoding, minimal PDF writer with long-page splitting, CBZ writer |
| `pipeline.rs` | chapter orchestration, caching, output layout, offline demo |
| `doctor.rs` | diagnostics + optional AI debugging companion |
| `dream.rs` | note/TODO mining, AI/local task picker, spec/plan/prompt files, external agent runner with timeout and git checkpoints, morning report |
| `ui.rs` | `tiny_http` local dashboard, job spawning + log polling, embedded bilingual HTML |

## Design decisions

- **Why no bundled OCR model?** A high-quality multilingual manga OCR + bubble detector would add tens to hundreds of MB and platform-specific builds. KUMO instead supports (a) any vision-capable LLM through the same OpenAI-compatible endpoint, and (b) sidecar JSON annotations from any OCR or manual pass, keeping the binary small and quality high.
- **Why custom PDF writer?** Webtoon pages can be 10,000+ px tall. The writer embeds JPEGs as DCTDecode XObjects and splits strips longer than 12,000 pt into sequential pages, avoiding heavy dependencies.
- **Why cosmic-text?** It provides pure-Rust bidi + complex shaping (rustybuzz/HarfBuzz shaping inside) so Persian joins, ZWNJ and Nastaliq work without system libraries on both Linux and Windows.
- **Concurrency model:** CLI `translate` is sequential and predictable; `kumo ui` spawns child `kumo` processes for jobs and reads their log files, so a crashing job never takes down the dashboard.
- **Sleepytoken-inspired Dream mode:** keeps every task in its own folder + local git repository so work is never lost, writes `REPORT.md` after every checkpoint, and never pushes or publishes.

## Output layout

```
<output>/
  _cache/annotations/<stem>.annotations.json   # translated bubble cache (resumable)
  pages/001_<stem>.jpg
  pages/zzz_kumo_end.jpg
  <chapter>-fa.pdf
  <chapter>-fa.cbz
```
