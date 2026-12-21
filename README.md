<div align="center">

# ☁️ KUMO

**AI-powered manga & manhwa translation studio — built in Rust, bilingual (English / فارسی), Linux + Windows.**
**استودیوی ترجمه‌ی مانهوا و مانگا با هوش مصنوعی — نوشته‌شده با Rust، دو زبانه (انگلیسی / فارسی)، لینوکس و ویندوز.**

[![CI](https://github.com/khiyarusa/kumo/actions/workflows/ci.yml/badge.svg)](https://github.com/khiyarusa/kumo/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
[![Release](https://img.shields.io/github/v/release/khiyarusa/kumo)](https://github.com/khiyarusa/kumo/releases)

</div>

---

<div align="center">
  <img src="assets/kumo-icon.png" alt="KUMO" width="96" style="border-radius:22px">
  <br><br>
  <img src="docs/assets/dashboard.png" alt="KUMO Studio dashboard — manga translation" width="880">
  <br>
  <sub>Dashboard v4 — sidebar workspace, midnight &amp; paper themes, live logs, previews, PDF/CBZ/long-strip downloads and native file pickers.<br>داشبورد نسخه‌ی ۴ — فضای کاری کناری، تم شب و کاغذی، لاگ زنده، پیش‌نمایش، دانلود PDF/CBZ/نوار بلند و انتخابگر بومی فایل.</sub>
  <br><br>
  <img src="docs/assets/dashboard-fa.png" alt="KUMO Studio dashboard (Persian RTL, Paper theme)" width="880">
  <br>
  <sub>Full RTL Persian interface with Matching Midnight / Paper themes · رابط کاملاً راست‌به‌چپ فارسی با تم‌های شب و کاغذی.</sub>
  <br><br>
  <sub>Novel pipeline (EPUB/TXT/MD → PDF · EPUB 3 · Markdown), lightbox page previews, human-in-the-loop translation editor and glossary learning are built into the same sidebar workspace.<br>پایپ‌لاین رمان، پیش‌نمایش صفحات، ویرایشگر ترجمه و یادگیری واژه‌نامه در همان فضای کاری یکپارچه قرار دارند.</sub>
</div>

---

## English

KUMO is a complete, local-first translation studio for **manga, manhwa/webtoons and light novels**. One small native binary replaces fragile browser automation and a pile of scripts:

1. **Read** — sends each page (or overlapping slices of tall webtoon strips) to any vision-capable OpenAI-compatible model and gets structured bubbles (`speech | narration | thought | system | shout | sfx`, text, box, optional tilt), with corrective retries and merge/dedupe. Or bring your own OCR as sidecar JSON.
2. **Translate (quality engine)** — scene-aware batches with KUMO's Persian scanlation style guide, per-series glossary, **story bible**, page look-ahead, cross-page history, correction-aware retries, **fidelity audit + editor review + critique/revise + heuristic QA repair** (quality modes `fast/balanced/high/ultra`), **translation memory**, **auto-shorten** for overflowing bubbles and Persian orthography/digit polishing.
3. **Render** — removes original lettering with a stroke-only diffusion inpaint, then typesets shaped Persian/Arabic text (RTL, ZWNJ, Nastaliq/display fonts, auto-fit inside bubbles, **rotated/tilted bubbles**, contrast halo on busy art, glass plates for narration/SFX, contrast-aware colours).
4. **Package** — choose any mix of **PDF** (primary high-quality output: long strips split cleanly, Unicode metadata), **CBZ** (with **ComicInfo.xml**), **JPG pages** and merged **long-strip webtoon images** (`--formats pdf,cbz,pages,long`), plus an optional fully procedural KUMO end page.
5. **Novels** — `kumo novel` turns EPUB, TXT, Markdown or HTML books into a print-ready A4 **PDF**, **EPUB 3** (RTL, embedded Vazirmatn, cover), **Markdown** and **TXT** with a literary Persian prompt, batched titles, glossary/TM reuse, optional review and resumable chapter caches. See [docs/NOVEL.md](docs/NOVEL.md).
6. **Series workflow** — `kumo series` translates a whole folder of chapters with a shared glossary, TM reuse and resume (`--skip-existing`).
7. **Agent tooling (MCP)** — `kumo mcp` runs a stdio Model Context Protocol server exposing 18 tools (`kumo_status`, `kumo_annotate`, `kumo_translate`, `kumo_series`, `kumo_novel`, `kumo_qa`, `kumo_learn`, glossary/TM/ideas/dream-plan/stats/doctor/ask) with clean stdout, captured logs and JSON reports; `--json` gives machine-readable output for scripts. See [docs/MCP.md](docs/MCP.md).
8. **Friendly everywhere** — double-click `kumo.exe` (or run `kumo`) for a clean colour interactive menu; `kumo studio` opens the dashboard (on Windows in a chromeless Edge/Chrome app window); native Windows/macOS/Linux file pickers; installers for Windows and Linux.
9. **Dream (overnight ideas)** — inspired by *sleepytoken*: mines TODO/IDEAS/NOTES files, **source-code TODO/FIXME comments** and your pin queue, turns the best ideas into specs and prompts, optionally runs an external coding agent with timeout, sanitized environment and local git checkpoints, and writes a morning report.
10. **AI companion & dashboard v4** — `doctor --ai`, `ask`, and a polished bilingual local studio (sidebar workspace, Midnight/Paper themes, lightbox previews, keyboard shortcuts, RTL) with live logs, **page previews**, PDF/EPUB/CBZ/MD/TXT downloads, job cancel, onboarding checklist, settings/glossary editors, novel card, Dream controls and stats.

### Highlights in v0.5.x ✨

- **Back-translation verification (ultra)**: after fidelity audit → editor review → critique/revise, KUMO translates its Persian back to literal English (blind to the source), compares it with the original and fixes any hidden meaning drift — added/omitted details, wrong subject/tense/negation, numbers, singular/plural, altered jokes. Reports keep `quality_mode` + `qa_remaining`.
- **Translation editor & learning (human-in-the-loop)**: new dashboard card loads a chapter's `_cache/annotations`, lets you edit any Persian line and save — the cache is updated atomically (source-conflict checked) and **your edits are taught to the translation memory**. CLI `kumo learn <path>` / MCP `kumo_learn` do the same from edited caches, sidecars or novel caches.
- **Free QA anywhere**: `kumo qa <path> [--json] [--strict]` / MCP `kumo_qa` runs all heuristic checks (untranslated, missing Persian, glossary, numbers, leftover English, length, duplicates) over existing caches with auto-discovered `glossary.toml` — zero AI calls, perfect for CI gating and agents.
- **Robust vision pipeline**: pages needing OCR are annotated **in parallel** (`ai.vision_concurrency`, default 2) before translation; failing tall slices are **recursively split into overlapping halves** instead of aborting the chapter; annotations get sanitised (reversed/clamped boxes, degenerate drops, rotation ±45°, kind normalisation); extra input formats **GIF/BMP/TIFF**.
- **Polished outputs**: **PDF bookmarks/outline** for novels (Unicode chapter titles, TOC panel), zero-copy CBZ writer, custom auto-open browser dashboard, TUI, 18 MCP tools, story bible + quality presets, novel pipeline (PDF/EPUB/MD/TXT), long strips, rotated bubbles + halo, static Linux + Windows builds.
- **Multi-series production pipeline (`pipeline/`)**: series configs (`series/<id>/{series.json,glossary.toml,story-bible.md}`) and one runner for **manhwa, manhua, manga and novels** — direct source downloads (MangaPill, MangaRead, TopManhua, Vortex Scans + MangaDex chapter fallback; no proxy), VLM OCR with local RapidOCR box verification or KURU OCR with overlapping-band voting, parallel ultra translation, QA/render gates, Telegram + Cloudflare D1 + GitHub archive publisher, and bounded offload workers. Ships the TBATE, JJK, Chainsaw Man, Solo Leveling and The Ancient Sovereign of Eternity configs. See `pipeline/README.md`.
- **v0.7.0 cleaner**: leak-proof bubble-interior mask + adaptive halo cleanup removes wide drop shadows/streaks beyond the OCR box with no ghost English and no background bleed; bubble outlines, gradients and outside artwork stay untouched.
- **v0.6.0 precision renderer**: two-phase rendering + glyph-shaped lettering removal with pyramid harmonic inpainting limited to each bubble's own paper colours — no ghost lettering, no rectangular fill patches, no colour bleed between adjacent bubbles; adaptive handling for glowing dark bubbles, tinted light bubbles and multi-paragraph system panels; opaque glass plates; balanced long-page PDF splitting (no tiny leftover strip pages). QA (v0.5.1) no longer flags stat-only system lines with Persian digits (`[MP: ۱۰۹٬۴۳۳]`).
- **Benchmarks**: on Solo Leveling ch. 135 (latest chapter translated by the legacy KURU pipeline, same model), blind randomized A/B judge over 48 differing lines → **KUMO wins 23, legacy 15, ties 10**; on ch. 130 (first chapter produced end-to-end by the v0.5.2 Linux binary) 65 differing lines → **KUMO 42, legacy 16, ties 7** before editing and **37–6–8** after an 18-line editor pass; legacy Chromium render 193 s vs KUMO 27 s. Reports: [docs/QUALITY_EVAL_CH135.md](docs/QUALITY_EVAL_CH135.md) · [docs/QUALITY_EVAL_CH130.md](docs/QUALITY_EVAL_CH130.md) · Guide: [docs/QUALITY.md](docs/QUALITY.md).

See [CHANGELOG.md](CHANGELOG.md) for everything.

### Why Rust?
- One small native binary for Linux and Windows — no Python, Node, Chromium or runtime installs.
- Low memory footprint; deterministic image + text layout; atomic, safe file handling.
- Pure-Rust stack: `image`, `cosmic-text` (shaping/RTL), `ureq` + rustls, `tiny_http`, `zip`, `clap`.

### Quick start

**Windows (one line, PowerShell):**

```powershell
irm https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-windows.ps1 | iex
```

This installs `kumo.exe` (with the KUMO icon embedded) to `%LOCALAPPDATA%\KUMO`, adds it to your PATH, creates **KUMO Studio** Start Menu / Desktop shortcuts with the KUMO icon, and launches the dashboard in a clean Edge/Chrome app window. You can also just download `kumo-windows-x86_64.exe` and double-click it — a UTF-8 colour menu opens (Enter = Studio dashboard). Set `KUMO_BROWSER=default` to use your default browser instead of the app window.

**Linux (one line):**

```bash
curl -fsSL https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-linux.sh | bash
```

Or download prebuilt binaries from [Releases](https://github.com/khiyarusa/kumo/releases) — Linux `kumo-linux-x86_64` (static musl build, runs on any distro without glibc dependencies), Windows `kumo-windows-x86_64.exe` and the `kumo.ico` app icon — or build from source:

```bash
git clone https://github.com/khiyarusa/kumo.git
cd kumo
cargo build --release
```

Try the offline demo (no API key needed) and inspect `pages/*.jpg`, PDF and CBZ:

```bash
kumo demo --output ./kumo-demo
```

Create your config (any OpenAI-compatible API: DeepSeek, OpenRouter, OpenAI, local vLLM/Ollama, ...):

```bash
kumo init \
  --api-key "sk-..." \
  --base-url "https://api.deepseek.com/v1" \
  --model "deepseek-chat" \
  --vision-model "your-multimodal-model" \
  --ui-lang fa --target-lang fa
```

Translate a chapter folder, CBZ or single image (PDF is the primary output; add CBZ/pages/long strip as needed):

```bash
kumo translate ./chapter-42 --output ./out/ch42
# → pages/*.jpg, ch42-fa.pdf, ch42-fa.cbz, kumo-report.json

# webtoon long-strip export + agent-friendly JSON report
kumo translate ./chapter-42 -o ./out/ch42 --formats pdf,long --json

# best quality: fidelity audit + editor review + critique + QA repair
kumo translate ./chapter-42 -o ./out/ch42 --quality ultra
# translate-only: review/edit text first, then render from cache (no extra AI calls)
kumo translate ./chapter-42 -o ./out/ch42 --quality high --translate-only
kumo translate ./chapter-42 -o ./out/ch42 --formats pdf,cbz,pages,long
```

Translate a whole series (chapter folders and/or `.cbz` files inside one folder):

```bash
kumo series ./my-series --output ./my-series-fa --skip-existing
```

Translate a light novel / web novel into PDF + EPUB + Markdown (+ TXT, preview pages):

```bash
kumo novel ./book.epub -o ./out/book --formats all --author "A. Writer"
```

Open the bilingual dashboard (or `kumo studio` to also open your browser):

```bash
kumo studio   # http://127.0.0.1:8787 (opens browser)
kumo ui       # server only
```

Use KUMO from an AI agent (Claude Code, Codex, Cursor, custom MCP clients):

```bash
claude mcp add kumo -- kumo mcp
```

See [docs/MCP.md](docs/MCP.md).

### Translation quality engine & story bible

```bash
# build/update glossary + story bible from a chapter's annotations
kumo translate ./series/ch-01 -o ./out/ch-01 --annotations-only
kumo glossary extract ./series/ch-01 -o ./series/glossary.toml --bible
# translate with the quality mode you need (or set style.quality in config / dashboard)
kumo translate ./series/ch-01 -o ./out/ch-01 --quality ultra
kumo novel ./book.epub --quality high --bible ./series/story-bible.md
```

| Mode | Pipeline per batch | Cost | Use |
| --- | --- | --- | --- |
| `fast` | Draft only | 1× | previews, bulk drafts |
| `balanced` (default) | Draft → QA → targeted repair | 1× (+ tiny repair only if flagged) | everyday chapters |
| `high` | Draft → fidelity audit → editor review → QA repair | ≈3× | final chapters, dialogue/joke-heavy scenes |
| `ultra` | + ruthless critique/revise + 2 QA repair rounds | ≈4× | flagship releases, quality benchmarks |

The QA pass runs entirely in Rust and flags untranslated lines, missing glossary terms, dropped numbers, leftover English, length anomalies and duplicates; only flagged lines are sent to the AI fixer with the exact problem list. `kumo-report.json` records `quality_mode` and `qa_remaining`. Run `kumo qa ./out/chapter --strict` anytime (free) to audit an existing translation; edit lines in the dashboard **Translation editor & learning** card (or cache JSON) and save — KUMO updates the cache and teaches the TM (`kumo learn ./out/chapter`). Details, genre tuning tips and workflows: [docs/QUALITY.md](docs/QUALITY.md).

### Series glossary & translation memory

Put a `glossary.toml` next to your chapters (or point to it with `--glossary`):

```toml
series = "Solo Leveling"
extra_rules = ["Jin-Woo speaks informally with close allies."]

[terms]
"Sung Jin-Woo" = "سونگ جین وو"
"Shadow Monarch" = "پادشاه سایه"
```

```bash
kumo glossary add "Guild" "گیلد"            # edits ./glossary.toml (or --file path)
kumo glossary rule "System text stays concise."
kumo glossary list

# Build/expand a glossary from annotations with AI:
kumo translate ./chapter-12 --annotations-only
kumo glossary extract ./chapter-12

kumo tm stats
kumo tm search "guard"
kumo tm export ./tm.tsv
```

Details: [docs/GLOSSARY_AND_MEMORY.md](docs/GLOSSARY_AND_MEMORY.md).

### How annotations reach KUMO

**Vision AI (default when no sidecar exists):** for each page, KUMO slices very tall webtoon pages into overlapping bands, asks your `vision_model` for JSON bubbles and merges/deduplicates slices (with retries and shape validation). Vision mode needs a multimodal model wired to the API.

**Sidecar JSON (works with any OCR / manual pass / script):** put `<image-stem>.json` next to each page:

```json
{
  "bubbles": [
    { "type": "speech", "text": "I can't back down now.", "bbox": [120, 340, 880, 520], "translated": "الان دیگه نمی‌تونم عقب بکشم." },
    { "type": "system", "text": "[EFFECT: PARALYZE HAS BEEN ACTIVATED.]", "bbox": [180, 900, 820, 990] }
  ]
}
```

`bbox` is `[x0, y0, x1, y1]` in 0..1000 page coordinates. If `translated` is present it is used as-is; otherwise KUMO asks the configured model. Results are cached in `<output>/_cache/annotations/`.

### Persian typography built in

- Bundled OFL fonts: **Vazirmatn** Regular/Bold (dialogue), **Lalezar** (shouts/SFX), **Noto Nastaliq Urdu** (endings / end page).
- Proper RTL shaping via `cosmic-text`; ZWNJ and Arabic joining handled by shaping.
- Auto-fit binary search keeps every line inside its bubble; if even minimum size overflows, KUMO asks AI for a shorter phrasing and re-renders once.
- Luminance-aware ink choices; dark glass plates for narration/SFX with underlying lettering cleaned so nothing ghosts through.
- Configurable branding/end page: team name, channel, creator, optional custom image.

### Novels (`kumo novel`)

```bash
kumo novel ./book.epub -o ./book-fa --formats pdf,epub,md,txt,pages
kumo novel ./chapters-folder --glossary ./glossary.toml --tone formal
```

- Inputs: `.epub` (spine order + metadata), `.txt` (UTF-8/UTF-16 BOM; chapter headings like `Chapter 12`, `Prologue`, `فصل ۱۲`; scene breaks `* * *`), `.md` (headings, links, quotes), `.html`/`.xhtml`, or a folder of text files.
- Literary Persian prompt (polished narration + natural dialogue, idioms, system windows), glossary/TM reuse (`novel` / `novel-title` kinds), titles translated in one batch, failed batches auto-halved, optional `style.review`, per-chapter cache.
- Outputs: A4 **PDF** (aura cover, Nastaliq title, chapter headings, page numbers, running headers, `❖` scene breaks), **EPUB 3** (embedded Vazirmatn, RTL CSS, nav + NCX, cover), **Markdown**, **TXT**, preview pages; `novel-report.json` + novel stats.
- Full guide: [docs/NOVEL.md](docs/NOVEL.md).

### KUMO for AI agents (MCP)

`kumo mcp` speaks JSON-RPC 2.0 over stdin/stdout and exposes KUMO as 18 MCP tools: status, annotate, translate, series, novel, QA, learn, glossary list/add/rule/extract(+bible), TM stats/search, ideas, Dream plan (dry-run), stats, doctor and ask. stdout carries only protocol messages — translation logs are captured inside tool results. Read-only tools spend no tokens; write tools return structured JSON reports.

```json
{"mcpServers": {"kumo": {"command": "/path/to/kumo", "args": ["mcp"]}}}
```

Details and tool schemas: [docs/MCP.md](docs/MCP.md).

### KUMO Dream 🌙

```bash
kumo pin "add a dark mode to the dashboard"     # queue an idea
kumo ideas --workspace .                        # ranked ideas from notes, pins and code TODOs
kumo dream --workspace . --duration 2h --dry-run
kumo dream --workspace . --duration 2h --max-tasks 3 --agent 'claude -p "{prompt_file}"'
kumo report                                     # morning report
```

- Mines `TODO.md`, `IDEAS.md`, `NOTES.md`, `ROADMAP.md`, `BACKLOG.md`, `PLAN.md`, `ideas/*.md`, checkboxes, `TODO:`/`FIXME:` lines, `TODO/FIXME/XXX/HACK` comments in source code, and your pin queue.
- With AI configured, picks tonight's best tasks and writes a concrete `SPEC.md`, plan and `PROMPT.md`; otherwise ranks locally and writes clean spec templates.
- Optional `--agent` runs in each task folder with a deadline-aware timeout, logs to `agent.log`, and commits local git checkpoints (count shown in the report).
- Safety: mandatory safety rules are appended to every prompt; the agent runs with a sanitized environment (KUMO secrets, git/GitHub/publish tokens, cloud credentials stripped). KUMO Dream never pushes, publishes, spends money or reads secrets; every task lives in `~/.kumo/dreams/<date>/<task>/`.

Details: [docs/DREAM_MODE.md](docs/DREAM_MODE.md).

### Dashboard v4 (`kumo ui` / `kumo studio`)

- **Application shell**: sidebar workspace (Studio, Novel, Queue, Glossary, Editor, Dream, Diagnostics, Settings), sticky glass top bar, stat cards with icons and live platform/version badge.
- **Midnight & Paper themes** — instant toggle (persisted), plus `?theme=light` / `?theme=dark` and `?lang=fa` / `?lang=en` URL overrides; pixel-tuned contrast in both themes.
- Translate & Novel cards: input/output/glossary paths, options, live log, cancel, **rendered page previews** with click-to-zoom **lightbox**, PDF/EPUB/CBZ/MD/TXT downloads, native file pickers; Ctrl/Cmd+Enter starts the job.
- Jobs queue with status chips, log viewer, cancel for running jobs; Settings editor (AI, translation, render, branding, dream) with validation and env-only keys never persisted.
- Global glossary editor, translation editor & TM learning, Doctor (with AI diagnosis), Ask KUMO AI, Dream panel with ideas, logs and morning report.
- Fully bilingual EN/FA with RTL, keyboard accessible, responsive, zero external web assets or CDNs.
- **Windows**: `kumo studio` opens the dashboard in a clean chromeless Edge/Chrome app window; `kumo.exe` ships with the KUMO icon, UTF-8 + ANSI colours in classic consoles, and installers create Start Menu / Desktop shortcuts with the icon.

### CLI overview

| Command | Purpose |
| --- | --- |
| `kumo init` | Create/update config (`api_key`, `base_url`, `model`, `vision_model`, languages). |
| `kumo config [--json]` | Show active config (API key redacted). |
| `kumo doctor [--ai] [--json]` | Check fonts, folders, tools, API connectivity; `--ai` asks the model to debug your setup. |
| `kumo translate <input> [-o out] [--quality fast\|balanced\|high\|ultra] [--formats pdf,cbz,pages,long] [--translate-only] [--json] [--mock] [--force] [--no-end-page] [--annotations-only] [--glossary FILE] [--bible FILE] [--series NAME]` | Full translation pipeline for a folder, CBZ/ZIP or image. |
| `kumo series <folder> [-o out] [--quality …] [--formats …] [--bible FILE] [--json] [--mock] [--force] [--no-end-page] [--skip-existing] [--glossary FILE]` | Translate every chapter folder / CBZ in a series. |
| `kumo novel <input> [-o out] [--quality …] [--formats pdf,epub,md,txt,pages] [--title T] [--author A] [--tone formal\|colloquial] [--glossary FILE] [--bible FILE] [--mock] [--force] [--json]` | Translate a light novel / web novel (EPUB/TXT/MD/HTML/folder) to PDF, EPUB, MD, TXT. |
| `kumo glossary [--file FILE] list\|add\|remove\|rule\|extract` | Manage series glossaries; `extract [--bible] [--out FILE] [--force]` builds one with AI (and a `story-bible.md` with `--bible`). |
| `kumo tm stats\|search\|export\|clear` | Inspect/manage translation memory. |
| `kumo stats [--json]` | Aggregate translation history. |
| `kumo qa <path> [--glossary FILE] [--json] [--strict]` | Free heuristic QA over caches/sidecars (no AI); `--strict` exits non-zero on issues. |
| `kumo learn <path> [--json]` | Learn translations from edited caches/sidecars/novel caches into the TM. |
| `kumo demo` | Offline rendered demo (Persian shaping, PDF & CBZ) — no API needed. |
| `kumo ask "…" [--file log.txt]` | Ask the configured AI assistant, optionally with a context file. |
| `kumo ideas [--workspace DIR] [--json]` | Ranked unfinished ideas. |
| `kumo pin "idea"` | Queue an idea for the next Dream night. |
| `kumo dream [--until HH:MM] [--duration 90m] [--max-tasks N] [--dry-run] [--agent CMD] [--mock]` | Overnight idea → spec → agent workflow. |
| `kumo report [--dir DIR]` | Show the latest morning report. |
| `kumo ui [--port 8787] [--host 127.0.0.1] [--open]` | Bilingual local web studio (server). |
| `kumo studio [--port 8787]` | Start the dashboard in a clean app window (Edge/Chrome `--app` on Windows) or your browser. |
| `kumo mcp` | Run the MCP stdio server for AI agents. |
| `kumo` (no arguments) | Friendly interactive menu in a terminal (double-click friendly on Windows). |

Global flags: `--config <path>`, `--lang en|fa`.

### Output layout

```
# manga / manhwa
<output>/
  _cache/annotations/<stem>.annotations.json   # resumable bubble cache (with translations)
  pages/001_<stem>.jpg                         # rendered pages (format: pages)
  pages/zzz_kumo_end.jpg                       # optional end page
  <chapter>-fa.pdf                             # main PDF (Unicode title, long pages split)
  <chapter>-fa.cbz                             # CBZ + ComicInfo.xml
  <chapter>-fa-long.jpg (or -long-01.jpg …)    # merged webtoon long strip (format: long)
  kumo-report.json                             # per-run stats + timing breakdown

# novel / light novel
<output>/
  _cache/novel/ch-0001.json                    # resumable chapter cache
  <book>-fa.pdf                                # A4 print-ready PDF (cover + typeset pages)
  <book>-fa.epub                               # EPUB 3 (RTL, embedded Vazirmatn, cover)
  <book>-fa.md / <book>-fa.txt                 # selectable text
  pages/001.jpg …                              # preview pages (format: pages)
  novel-report.json
```

### Configuration (`~/.kumo/config.toml` or `$KUMO_HOME/config.toml`)

See [`config/kumo.example.toml`](config/kumo.example.toml). Environment overrides: `KUMO_API_KEY`/`OPENAI_API_KEY`, `KUMO_BASE_URL`/`OPENAI_BASE_URL`, `KUMO_MODEL`, `KUMO_VISION_MODEL`, `KUMO_LANG`, `KUMO_TARGET_LANG`.

### Safety & privacy

- Everything runs locally; your API key stays in your config/env and is never sent anywhere except the API endpoint you configure. Keys are redacted in config views, reports and the dashboard.
- KUMO does not scrape sites or bypass paywalls; feed it pages you have the right to translate.
- Dream agents run with local commits only and a stripped environment; review diffs before merging/pushing.

### Development

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

CI builds and tests on Linux and Windows. Docs: [Architecture](docs/ARCHITECTURE.md) · [Translation & Typography](docs/TRANSLATION.md) · [Quality engine & story bible](docs/QUALITY.md) · [ch135 quality evaluation vs legacy KURU](docs/QUALITY_EVAL_CH135.md) · [Glossary & Memory](docs/GLOSSARY_AND_MEMORY.md) · [Novel pipeline](docs/NOVEL.md) · [MCP for AI agents](docs/MCP.md) · [Dream Mode](docs/DREAM_MODE.md) · [AI Companion](docs/AI_COMPANION.md) · [KUMO vs old KURU pipeline](docs/KURU_COMPARISON.md).

---

## فارسی

**کومو** یه استودیوی کامل و محلی برای ترجمه‌ی فصل‌های مانگا و مانهواست که با یک فایل اجرایی کوچک Rust جای اتوماسیون شکننده‌ی مرورگر و کلی اسکریپت پراکنده رو می‌گیره:

۱. **خواندن** — هر صفحه (یا برش‌های هم‌پوشان صفحات بلند وب‌تون) رو به هر مدل بینایی سازگار با OpenAI می‌فرسته و حباب‌ها (`speech | narration | thought | system | shout | sfx`، متن، کادر) رو می‌گیره؛ یا فایل JSON کنار تصویر (از هر OCR دلخواه) رو می‌خونه.
۲. **ترجمه** — دسته‌ای و صحنه‌آگاه با سبک کومو (فارسی محاوره‌ای طبیعی، گلاسری هر سری، لحن شخصیت‌ها، طعنه و تیکه)، حافظه‌ی متن صفحات قبل، تلاش مجدد هوشمند با نمایش خطای مدل، بازبینی اختیاری، **حافظه‌ی ترجمه** و **کوتاه‌سازی خودکار** حباب‌های پر.
۳. **رندر** — متن اصلی فقط روی خود حروف با inpaint پاک می‌شه و فارسی با شکل‌دهی درست راست‌به‌چپ، فونت‌های Vazirmatn/Lalezar/نستعلیق، auto-fit داخل حباب، رنگ‌های هوشمند بر اساس روشنایی پس‌زمینه و پلیت شیشه‌ای برای نریشن/افکت (با پاک‌سازی متن زیر پلیت) کشیده می‌شه.
۴. **بسته‌بندی** — صفحات JPG، فایل PDF (برش تمیز صفحات بلند + عنوان یونیکد) و CBZ همراه **ComicInfo.xml** + صفحه‌ی پایان رویه‌ی کومو.
۵. **کل سری** — دستور `kumo series` همه‌ی فصل‌ها یا CBZهای یک پوشه رو با گلاسری مشترک، استفاده از حافظه‌ی ترجمه و قابلیت ادامه (`--skip-existing`) ترجمه می‌کنه.
۶. **حالت رویا (الهام از sleepytoken)** — از فایل‌های TODO/IDEAS/NOTES، کامنت‌های `TODO/FIXME` داخل کد و صف پین ایده‌ها رو درمیاره، بهترین‌ها رو با AI به SPEC و پرامپت تبدیل می‌کنه، اختیاری یه ایجنت کدنویسی رو با مهلت زمانی، محیط پاک‌سازی‌شده و کامیت‌های محلی گیت اجرا می‌کنه و صبح REPORT.md می‌ده.
۷. **همراه هوش مصنوعی و داشبورد** — `doctor --ai`، `ask` و داشبورد `kumo ui` با لاگ زنده، **پیش‌نمایش صفحات**، دانلود PDF/CBZ، لغو کار، ویرایشگر تنظیمات و واژه‌نامه، کنترل رویا و آمار.

### تازه‌های نسخه‌ی 0.5.0 ✨
- **بازبینی با ترجمه‌ی برگشتی (Back-translation) در حالت ultra**: بعد از بازبینی وفاداری → ویرایشگر → نقد و اصلاح، فارسی فعلی بدون دیدن متن مبدأ به انگلیسی تحت‌اللفظی ترجمه می‌شود و با متن اصلی مقایسه می‌شود تا خطاهای پنهان معنایی (اضافه/حذف جزئیات، فاعل/زمان/منفی‌سازی، اعداد، مفرد/جمع، شوخی) پیدا و اصلاح شوند.
- **ویرایشگر ترجمه و یادگیری**: کارت جدید در داشبورد، کش فصل (`_cache/annotations`) را باز می‌کند؛ هر خط فارسی را ویرایش و ذخیره کن — کش به‌صورت اتمیک (با بررسی تطابق متن مبدأ) به‌روز می‌شود و **ویرایش‌هایت به حافظه‌ی ترجمه یاد داده می‌شود**. دستور `kumo learn <path>` و ابزار MCP `kumo_learn` همین کار را از CLI/ایجنت انجام می‌دهند.
- **QA رایگان هر زمان**: `kumo qa <path> [--json] [--strict]` و ابزار MCP `kumo_qa` همه‌ی بررسی‌های خودکار (ترجمه‌نشده، نبود فارسی، واژه‌نامه، اعداد، انگلیسی باقی‌مانده، طول، تکرار) را روی کش‌های موجود اجرا می‌کنند — بدون تماس با AI، عالی برای CI و ایجنت‌ها.
- **پایپ‌لاین بینایی مقاوم و سریع‌تر**: صفحاتی که نیاز به OCR دارن **موازی** و قبل از ترجمه پردازش می‌شن (`ai.vision_concurrency`، پیش‌فرض ۲)؛ برش‌های بلندِ ناموفق **بازگشتی به دو نیمه‌ی هم‌پوشان تقسیم** می‌شن؛ ورودی‌ها پاک‌سازی می‌شن (کادر معکوس/خارج از محدوده، حذف موارد بی‌ارزش، چرخش ±۴۵°، نوع استاندارد)؛ فرمت‌های **GIF/BMP/TIFF** هم اضافه شدن.
- **خروجی‌های حرفه‌ای‌تر**: **بوکمارک/فهرست PDF** برای رمان (عنوان‌های یونیکد فصل‌ها، پنل TOC)، نویسنده‌ی CBZ بدون کپی اضافی، ۱۸ ابزار MCP، همراه با همه‌ی قابلیت‌های قبلی: انجیل داستان، حالت‌های کیفیت، رمان (PDF/EPUB/MD/TXT)، نوار بلند وب‌تون، حباب‌های چرخیده، داشبورد و منوی تعاملی.
- **ارزیابی در برابر KURU قدیمی روی فصل ۱۳۵ سولو لولینگ** (آخرین فصل ترجمه‌شده‌ی تیم قدیم، همان مدل): داوری کور A/B روی ۴۸ خط → **KUMO ۲۳ برد، قدیمی ۱۵ برد، ۱۰ مساوی**؛ خطوط بدون فارسی ۲ (فقط نقطه‌چین) در برابر ۷. گزارش: `docs/QUALITY_EVAL_CH135.md`.

### شروع سریع
```bash
kumo demo                                  # دموی آفلاین بدون کلید API
kumo init --api-key "sk-..." \
  --base-url "https://api.deepseek.com/v1" \
  --model "deepseek-chat" \
  --vision-model "مدل-بینایی" \
  --ui-lang fa --target-lang fa
kumo translate ./chapter-42 --output ./out/ch42 --formats pdf,cbz,pages,long
kumo series ./my-series --output ./my-series-fa --skip-existing
kumo novel ./book.epub -o ./book-fa --formats pdf,epub,md,txt,pages
kumo glossary extract ./chapter-01 -o ./glossary.toml --bible   # واژه‌نامه + انجیل داستان
kumo translate ./chapter-42 -o ./out/ch42 --quality ultra      # بهترین کیفیت ترجمه
kumo qa ./out/ch42 --strict                # بررسی کیفیت رایگان بدون AI
kumo learn ./out/ch42                      # یادگیری ویرایش‌ها در حافظه‌ی ترجمه
kumo studio                                # داشبورد در پنجره‌ی تمیز برنامه / مرورگر
claude mcp add kumo -- kumo mcp            # استفاده توسط ایجنت‌های هوش مصنوعی
```
> ویندوز: کافی است `kumo-windows-x86_64.exe` را دانلود و دابل‌کلیک کنید، یا در PowerShell اجرا کنید (نصب‌کننده میان‌بر با آیکون KUMO می‌سازد و داشبورد را در پنجره‌ی تمیز برنامه باز می‌کند):
> `irm https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-windows.ps1 | iex`
> لینوکس: `curl -fsSL https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-linux.sh | bash`

### واژه‌نامه و حافظه‌ی ترجمه
```bash
kumo glossary add "Sung Jin-Woo" "سونگ جین وو"
kumo glossary rule "لحن سیستم‌پیام‌ها کوتاه و رسمی باشد."
kumo translate ./chapter-12 --annotations-only
kumo glossary extract ./chapter-12          # ساخت/تکمیل واژه‌نامه با AI
kumo tm stats
kumo tm search "guard"
```
جزئیات بیشتر در [docs/GLOSSARY_AND_MEMORY.md](docs/GLOSSARY_AND_MEMORY.md).

### حالت رویا
```bash
kumo pin "یه ایده برای شب"
kumo ideas --workspace .
kumo dream --workspace . --duration 2h --max-tasks 3 --dry-run
kumo dream --workspace . --duration 2h --agent 'claude -p "{prompt_file}"'
kumo report
```
کومو هیچ‌وقت push نمی‌کنه، منتشر نمی‌کنه، پول خرج نمی‌کنه یا سراغ secretها نمی‌ره؛ همه‌ی تسک‌ها در `~/.kumo/dreams/<تاریخ>/` با کامیت محلی و گزارش صبحگاهی ذخیره می‌شن و ایجنت با محیط پاک‌سازی‌شده اجرا می‌شه.

### مجوز
کد پروژه با مجوز MIT؛ فونت‌های همراه با مجوز OFL (فایل‌های مجوز در `assets/fonts/`).
