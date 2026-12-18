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
  <img src="docs/assets/dashboard.png" alt="KUMO Studio dashboard — manga translation" width="880">
  <br>
  <sub>Manga &amp; webtoon translation — live logs, previews, PDF/CBZ/long-strip downloads, native file pickers.<br>ترجمه‌ی مانگا و وب‌تون — لاگ زنده، پیش‌نمایش، دانلود PDF/CBZ/نوار بلند و انتخابگر بومی فایل.</sub>
  <br><br>
  <img src="docs/assets/dashboard-novel.png" alt="KUMO Studio — novel translation card" width="880">
  <br>
  <sub>Novel pipeline — EPUB/TXT/MD → A4 PDF, EPUB 3, Markdown with preview pages.<br>پایپ‌لاین رمان — EPUB/TXT/MD ← PDF چاپی، EPUB 3 و Markdown با پیش‌نمایش صفحات.</sub>
  <br><br>
  <img src="docs/assets/dashboard-fa.png" alt="KUMO Studio dashboard (Persian, RTL)" width="880">
  <br>
  <sub>Full RTL Persian interface · رابط کاملاً راست‌به‌چپ فارسی.</sub>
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
7. **Agent tooling (MCP)** — `kumo mcp` runs a stdio Model Context Protocol server exposing 16 tools (`kumo_status`, `kumo_annotate`, `kumo_translate`, `kumo_series`, `kumo_novel`, glossary/TM/ideas/dream-plan/stats/doctor/ask) with clean stdout, captured logs and JSON reports; `--json` gives machine-readable output for scripts. See [docs/MCP.md](docs/MCP.md).
8. **Friendly everywhere** — double-click `kumo.exe` (or run `kumo`) for a clean interactive menu; `kumo studio` opens the dashboard in your browser; native Windows/macOS/Linux file pickers in the dashboard; installers for Windows and Linux.
9. **Dream (overnight ideas)** — inspired by *sleepytoken*: mines TODO/IDEAS/NOTES files, **source-code TODO/FIXME comments** and your pin queue, turns the best ideas into specs and prompts, optionally runs an external coding agent with timeout, sanitized environment and local git checkpoints, and writes a morning report.
10. **AI companion & dashboard v3** — `doctor --ai`, `ask`, and a bilingual local web studio with live logs, **page previews**, PDF/EPUB/CBZ/MD/TXT downloads, job cancel, onboarding checklist, settings/glossary editors, novel card, Dream controls and stats.

### Highlights in v0.4.0 ✨

- **Multi-stage quality engine**: `--quality fast|balanced|high|ultra` (also `[style].quality` + dashboard selector). `balanced` (default) = draft + QA + targeted repair; `high` adds a **fidelity audit** + **senior editor review**; `ultra` adds **ruthless critique/revise** + two QA repair rounds.
- **Story bible (`story-bible.md`)**: auto-discovered next to chapters like `glossary.toml`; generated with `kumo glossary extract <input> --bible` — setting, tone/comedy, character voices & address forms, running gags, continuity notes. Keeps jokes and voices consistent across chapters and works for manga and novels.
- **Heuristic QA (free, Rust-side)** + targeted AI repair: untranslated lines, missing Persian output, glossary terms (ZWNJ-tolerant), dropped numbers, leftover English, overlong/too-short text, accidental duplicates; reports expose `quality_mode` and `qa_remaining`.
- **Tuned prompts & typography**: fidelity-first rules; dialogue + colloquial narration contractions vs formal scenes; natural address forms («پادشاهم»، «هیونگ‌نیم»); S-Rank/rankers/ordinal/scanlation-shorthand conventions; Persian orthography polish (ي/ك→ی/ک, punctuation, ZWNJ-safe spacing, digits); look-ahead source lines from the next page.
- **`--translate-only`**: translate and update cache/TM/report without rendering; review or edit text, then render from cache with zero extra translation calls.
- **Benchmarked vs legacy KURU on Solo Leveling ch. 135** (latest chapter it translated, same model): blind randomized A/B judge over 48 differing lines → **KUMO v0.4 wins 23, legacy 15, ties 10** (first pass was 23 vs 24); KUMO leaves only 2 no-Persian lines (pure ellipses) vs legacy 7, and transliterates credit blocks. Full report: [docs/QUALITY_EVAL_CH135.md](docs/QUALITY_EVAL_CH135.md) · Guide: [docs/QUALITY.md](docs/QUALITY.md).
- Keeps everything from v0.3: novel pipeline, flexible outputs (PDF/CBZ/pages/long), rotated bubbles + halo, MCP server, TUI, dashboard v3 + pickers, static Linux & Windows binaries.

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

This installs `kumo.exe` to `%LOCALAPPDATA%\KUMO`, adds it to your PATH, creates **KUMO Studio** shortcuts and launches the dashboard. You can also just download `kumo-windows-x86_64.exe` and double-click it — a clean colour menu opens (Enter = Studio dashboard in your browser).

**Linux (one line):**

```bash
curl -fsSL https://raw.githubusercontent.com/khiyarusa/kumo/main/scripts/install-linux.sh | bash
```

Or download prebuilt binaries from [Releases](https://github.com/khiyarusa/kumo/releases) — Linux `kumo-linux-x86_64` (static musl build, runs on any distro without glibc dependencies) and Windows `kumo-windows-x86_64.exe` — or build from source:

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

The QA pass runs entirely in Rust and flags untranslated lines, missing glossary terms, dropped numbers, leftover English, length anomalies and duplicates; only flagged lines are sent to the AI fixer with the exact problem list. `kumo-report.json` records `quality_mode` and `qa_remaining`. Details, genre tuning tips and workflows: [docs/QUALITY.md](docs/QUALITY.md).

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

`kumo mcp` speaks JSON-RPC 2.0 over stdin/stdout and exposes KUMO as 16 MCP tools: status, annotate, translate, series, novel, glossary list/add/rule/extract, TM stats/search, ideas, Dream plan (dry-run), stats, doctor and ask. stdout carries only protocol messages — translation logs are captured inside tool results. Read-only tools spend no tokens; write tools return structured JSON reports.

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

### Dashboard (`kumo ui`)

- Status + live stats strip (chapters, pages, bubbles, TM reuses).
- Translate: input/output/glossary paths, options, live log, cancel, **rendered page previews** and PDF/CBZ downloads.
- Jobs list with status chips, log viewer, cancel for running jobs.
- Settings editor (AI, translation, render, branding, dream) with validation; env-only keys are never written to disk.
- Global glossary editor, Doctor (with AI diagnosis), Ask KUMO AI, Dream panel with ideas, logs and morning report.
- Fully bilingual EN/FA with RTL, keyboard accessible, responsive, zero external web assets.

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
| `kumo demo` | Offline rendered demo (Persian shaping, PDF & CBZ) — no API needed. |
| `kumo ask "…" [--file log.txt]` | Ask the configured AI assistant, optionally with a context file. |
| `kumo ideas [--workspace DIR] [--json]` | Ranked unfinished ideas. |
| `kumo pin "idea"` | Queue an idea for the next Dream night. |
| `kumo dream [--until HH:MM] [--duration 90m] [--max-tasks N] [--dry-run] [--agent CMD] [--mock]` | Overnight idea → spec → agent workflow. |
| `kumo report [--dir DIR]` | Show the latest morning report. |
| `kumo ui [--port 8787] [--host 127.0.0.1] [--open]` | Bilingual local web studio (server). |
| `kumo studio [--port 8787]` | Start the dashboard and open it in your browser. |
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

### تازه‌های نسخه‌ی 0.4.0 ✨
- **موتور کیفیت چندمرحله‌ای**: `--quality fast|balanced|high|ultra` (در تنظیمات و داشبورد هم قابل انتخاب است). `balanced` (پیش‌فرض) = پیش‌نویس + QA + اصلاح هدفمند؛ `high` = بازبینی وفاداری + ویرایشگر ارشد + QA؛ `ultra` = نقد و اصلاح بی‌رحمانه + تا دو دور QA.
- **انجیل داستان (`story-bible.md`)**: مثل `glossary.toml` کنار فصل‌ها خودکار پیدا می‌شود و با `kumo glossary extract <input> --bible` ساخته/به‌روز می‌شود — زمینه و لحن، شوخی‌ها، صدا و نحوه‌ی خطاب هر شخصیت، و نکات پیوستگی. برای مانگا و رمان استفاده می‌شود.
- **QA خودکار و رایگان (Rust) + اصلاح هدفمند با AI**: خط ترجمه‌نشده، نبود متن فارسی، واژه‌های واژه‌نامه (با تحمل نیم‌فاصله)، اعداد جاافتاده، انگلیسی باقی‌مانده، طول غیرعادی و تکرار اشتباه؛ گزارش شامل `quality_mode` و `qa_remaining`.
- **پرامپت‌ها و تایپوگرافی دقیق‌تر**: وفاداری اول؛ محاوره‌ای طبیعی برای دیالوگ و روایت (در برابر صحنه‌های رسمی)؛ خطاب‌های طبیعی مثل «پادشاهم»/«هیونگ‌نیم»؛ قواعد «شکارچی رتبه S»، اعداد و اردینال‌ها؛ پاک‌سازی املا (ي/ك→ی/ک، نقطه‌گذاری، ارقام فارسی)؛ نگاه به صفحه‌ی بعد برای پیوستگی.
- **`--translate-only`**: فقط ترجمه و به‌روزرسانی کش/گزارش بدون رندر؛ متن را بازبینی کن و بعد بدون تماس مجدد با AI رندر بگیر.
- **ارزیابی در برابر KURU قدیمی روی فصل ۱۳۵ سولو لولینگ** (آخرین فصل ترجمه‌شده‌ی تیم قدیم، با همان مدل): در داوری کور و تصادفی A/B روی ۴۸ خط متفاوت، **KUMO v0.4 برنده ۲۳، قدیمی ۱۵، مساوی ۱۰** (پاس اول ۲۳ در برابر ۲۴)؛ خطوط بدون فارسی: ۲ (فقط نقطه‌چین) در برابر ۷؛ و بلوک عوامل به‌جای انگلیسی، فارسی‌نویسی شده. گزارش کامل: `docs/QUALITY_EVAL_CH135.md` و راهنما: `docs/QUALITY.md`.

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
kumo studio                                # داشبورد + باز شدن خودکار مرورگر
claude mcp add kumo -- kumo mcp            # استفاده توسط ایجنت‌های هوش مصنوعی
```
> ویندوز: کافی است `kumo-windows-x86_64.exe` را دانلود و دابل‌کلیک کنید، یا در PowerShell اجرا کنید:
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
