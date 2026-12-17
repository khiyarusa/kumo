<div align="center">

# ☁️ KUMO

**AI-powered manga & manhwa translation studio — built in Rust, bilingual (English / فارسی), Linux + Windows.**
**استودیوی ترجمه‌ی مانهوا و مانگا با هوش مصنوعی — نوشته‌شده با Rust، دو زبانه (انگلیسی / فارسی)، لینوکس و ویندوز.**

[![CI](https://github.com/khiyarusa/kumo/actions/workflows/ci.yml/badge.svg)](https://github.com/khiyarusa/kumo/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)

</div>

---

## English

KUMO is a complete, local-first translation studio for manga & manhwa chapters. It replaces fragile browser automation with a single fast Rust binary:

1. **Read** — sends each page (or tall webtoon slices) to any vision-capable OpenAI-compatible model and gets back structured bubbles (text, type, box), or reads sidecar JSON annotations from any OCR you already use.
2. **Translate** — sends a whole page/scene at once to any OpenAI-compatible chat model with KUMO's Persian scanlation style guide, per-series glossary, tone detection and optional review pass.
3. **Render** — removes the original lettering with a stroke-only diffusion inpaint, then typesets shaped Persian/Arabic text (RTL, ZWNJ, Nastaliq/display fonts, auto-fit inside bubbles, smart contrast colours, glass plates for narration/SFX).
4. **Package** — writes JPEG pages, a paginated PDF (long webtoon strips split cleanly) and a CBZ archive, plus an optional fully procedural KUMO end page.
5. **Dream (overnight ideas)** — inspired by *sleepytoken*: mines TODO/IDEAS/NOTES files and your pinned queue, turns the best unfinished ideas into specs and agent prompts, optionally runs an external coding agent overnight with git checkpoints and writes a morning report.
6. **AI companion** — built-in `doctor`, `ask`, and a bilingual local web dashboard (`kumo ui`) that can run translation/dream jobs, show live logs, and ask the configured AI to debug and improve your setup.

### Why Rust?
- One small native binary (~a few MB) for Linux and Windows, no Python/Node/Chromium runtime.
- Low memory footprint; deterministic image + text layout; safe file handling.
- Pure-Rust stack: `image`, `cosmic-text` (shaping/RTL), `ureq` + rustls, `tiny_http`, `zip`, `clap`.

### Quick start

Download a prebuilt binary from [Releases](https://github.com/khiyarusa/kumo/releases) (Linux `kumo-linux-x86_64`, Windows `kumo-windows-x86_64.exe`) or build from source:

```bash
git clone https://github.com/khiyarusa/kumo.git
cd kumo
cargo build --release
```

Try the offline demo (no API key needed):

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

Translate a chapter folder, CBZ or a single image:

```bash
kumo translate ./chapter-42 --output ./out/ch42
# → pages/*.jpg, ch42-fa.pdf, ch42-fa.cbz
```

Open the bilingual dashboard:

```bash
kumo ui   # http://127.0.0.1:8787
```

### How annotations reach KUMO

**Vision AI (default when no sidecar exists):** for each page, KUMO slices very tall webtoon pages into overlapping bands, asks your `vision_model` for JSON bubbles (`speech|narration|thought|system|shout|sfx`, text, normalized `bbox`) and merges/deduplicates the slices. Vision mode needs a multimodal model wired to the API.

**Sidecar JSON (works with any OCR / manual pass / script):** put `<image-stem>.json` next to each page (or inside the input folder):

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

- Bundled OFL fonts: **Vazirmatn** (dialogue), **Lalezar** (shouts/profanity), **Noto Nastaliq Urdu** (narration endings / end page).
- Proper RTL shaping via `cosmic-text`; ZWNJ and Arabic joining handled by HarfBuzz shaping inside `rustybuzz`.
- Auto-fit binary search keeps every line inside its bubble; luminance-aware ink choices; dark glass plates for narration & SFX so clean backgrounds stay clean.
- Configurable branding/end page: team name, channel, creator, optional custom image.

### KUMO Dream 🌙

```bash
kumo pin "add a dark mode to the dashboard"     # queue an idea
kumo ideas --workspace .                        # see ranked ideas mined from TODO/IDEAS/NOTES
kumo dream --workspace . --duration 2h --dry-run
kumo dream --workspace . --duration 2h --max-tasks 3 --agent 'claude -p "{prompt}"'
kumo report                                     # morning report
```

- Mines `TODO.md`, `IDEAS.md`, `NOTES.md`, `ROADMAP.md`, `BACKLOG.md`, `PLAN.md`, `ideas/*.md`, `- [ ]` checkboxes, and `TODO:`/`Idea:`/`Next:` lines.
- If AI is configured, asks the model to pick the best tasks and write a concrete `SPEC.md`, `PLAN`, and `PROMPT.md`; otherwise it ranks locally and writes templates.
- Optional `--agent` command runs in each task folder with timeout, logs to `agent.log`, and commits local git checkpoints.
- Safety: KUMO Dream never pushes, publishes, spends money, or reads secrets; every task lives in `~/.kumo/dreams/<date>/<task>/` with `REPORT.md` at the end.

### CLI overview

| Command | Purpose |
| --- | --- |
| `kumo init` | Create/update config (`api_key`, `base_url`, `model`, `vision_model`, languages). |
| `kumo config [--json]` | Show active config (API key redacted). |
| `kumo doctor [--ai] [--json]` | Check fonts, folders, tools, API connectivity; `--ai` asks the model to debug your setup. |
| `kumo translate <input> [-o out] [--mock] [--force] [--no-end-page] [--annotations-only]` | Full translation pipeline. |
| `kumo demo` | Offline rendered demo (Persian shaping, PDF & CBZ) — no API needed. |
| `kumo ask "…" [--file log.txt]` | Ask the configured AI assistant, optionally with a context file. |
| `kumo ideas [--workspace DIR] [--json]` | Ranked unfinished ideas. |
| `kumo pin "idea"` | Queue an idea for the next Dream night. |
| `kumo dream [--until HH:MM] [--duration 90m] [--max-tasks N] [--dry-run] [--agent CMD]` | Overnight idea → spec → agent workflow. |
| `kumo report [--dir DIR]` | Show latest morning report. |
| `kumo ui [--port 8787]` | Bilingual local web dashboard (status, translate job, doctor, ask, dream, logs). |

Global flags: `--config <path>`, `--lang en|fa`.

### Configuration (`~/.kumo/config.toml` or `$KUMO_HOME/config.toml`)

See [`config/kumo.example.toml`](config/kumo.example.toml). Environment overrides: `KUMO_API_KEY`/`OPENAI_API_KEY`, `KUMO_BASE_URL`/`OPENAI_BASE_URL`, `KUMO_MODEL`, `KUMO_VISION_MODEL`, `KUMO_LANG`, `KUMO_TARGET_LANG`.

### Safety & privacy

- Everything runs locally; your API key stays in your config/env and is never sent anywhere except the API endpoint you configure.
- KUMO does not scrape sites or bypass paywalls; feed it pages you have the right to translate.
- Dream agents run with local commits only; review diffs before merging/pushing.

### Development

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

CI builds and tests on Linux and Windows. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/TRANSLATION.md](docs/TRANSLATION.md), [docs/DREAM_MODE.md](docs/DREAM_MODE.md).

---

## فارسی

**کومو** یه استودیوی کامل و محلی برای ترجمه‌ی فصل‌های مانگا و مانهواست که به‌جای اتوماسیون شکننده‌ی مرورگر، با یک فایل اجرایی سریع Rust کار می‌کنه:

۱. **خواندن** — هر صفحه (یا برش‌های صفحات بلند وب‌تون) رو به هر مدل بینایی سازگار با OpenAI می‌فرسته و حباب‌ها (متن، نوع، کادر) رو می‌گیره؛ یا فایل JSON کنار تصویر (از هر OCR دلخواه) رو می‌خونه.
۲. **ترجمه** — کل صحنه/صفحه رو یک‌جا با همون سبک کومو (فارسی محاوره‌ای، گلاسری هر سری، لحن شخصیت‌ها، طعنه و تیکه، بازبینی اختیاری) ترجمه می‌کنه.
۳. **رندر** — متن انگلیسی رو با inpaint فقط روی خود حروف پاک می‌کنه و فارسی رو با شکل‌دهی درست راست‌به‌چپ، فونت‌های Vazirmatn/Lalezar/نستعلیق، auto-fit داخل حباب، رنگ‌های هوشمند و پلیت شیشه‌ای برای نریشن/افکت می‌کشه.
۴. **بسته‌بندی** — صفحات JPG، فایل PDF (برش تمیز صفحات بلند) و آرشیو CBZ + صفحه‌ی پایان اختیاری کومو.
۵. **حالت رویا (الهام از sleepytoken)** — از فایل‌های TODO/IDEAS/NOTES و صف پین ایده‌ها رو درمیاره، بهترین‌ها رو با هوش مصنوعی به SPEC و پرامپت تبدیل می‌کنه، اختیاری یه ایجنت کدنویسی رو شبانه اجرا می‌کنه (با کامیت‌های محلی گیت) و صبح REPORT.md می‌ده.
۶. **همراه هوش مصنوعی** — دستورات `doctor`، `ask` و داشبورد وب دو زبانه‌ی `kumo ui` (وضعیت، اجرای ترجمه/رویا با لاگ زنده، بررسی و عیب‌یابی با AI).

### شروع سریع
```bash
kumo demo                                  # دموی آفلاین بدون کلید API
kumo init --api-key "sk-..." \
  --base-url "https://api.deepseek.com/v1" \
  --model "deepseek-chat" \
  --vision-model "مدل-بینایی" \
  --ui-lang fa --target-lang fa
kumo translate ./chapter-42 --output ./out/ch42
kumo ui                                    # داشبورد: http://127.0.0.1:8787
```

### حالت رویا
```bash
kumo pin "یه ایده برای شب"
kumo ideas --workspace .
kumo dream --workspace . --duration 2h --max-tasks 3 --agent 'claude -p "{prompt}"'
kumo report
```
کومو هیچ‌وقت push نمی‌کنه، پیام نمی‌فرسته، پول خرج نمی‌کنه یا سراغ secretها نمی‌ره؛ همه‌ی تسک‌ها در `~/.kumo/dreams/<تاریخ>/` با کامیت محلی و گزارش صبحگاهی ذخیره می‌شن.

### مجوز
کد پروژه با مجوز MIT؛ فونت‌های همراه با مجوز OFL (فایل‌های مجوز در `assets/fonts/`).
