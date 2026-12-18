# Changelog

## v0.2.0 — 2026-12-17

**Translation quality & memory**
- Persistent **translation memory** (`~/.kumo/tm.json`): exact + conservative fuzzy reuse of previous lines across chapters without calling AI; `kumo tm stats|search|export|clear`.
- **Per-series glossaries** (`glossary.toml`): auto-discovered next to chapters / series root / output folder, merged with config glossary and style rules; `kumo glossary list|add|remove|rule|extract` with AI-assisted glossary building from cached annotations.
- **Auto-shorten** pass: lines that overflow their bubble at minimum font size trigger one AI shortening request and a clean re-render from the original page.
- **Corrective retries**: invalid JSON/shape from the model is shown back to it with the exact problem instead of blindly retrying; out-of-range bubble IDs can no longer panic.
- Scene history across pages, configurable tone (colloquial/formal), improved review pass and prompt rules for glossary fidelity.
- SFX are now translated and rendered; original lettering under translucent plates is cleaned so nothing ghosts through.

**Series & workflow**
- New `kumo series <folder>`: batch-translate every chapter folder / CBZ inside a series (glossary inherited from the series root, `--skip-existing`, summary + failure list).
- New `kumo stats` (aggregate history) and per-chapter `kumo-report.json` + `~/.kumo/history.jsonl`.
- CBZ archives now embed **ComicInfo.xml** (title, series, number, language, RTL manga flag, page count); PDFs carry proper **Unicode UTF-16 titles** and producer metadata.
- Crash-safe **atomic writes** for config, caches, PDF/CBZ and TM; stale rendered pages cleaned between runs.

**Dashboard (kumo ui) v2**
- Threaded request handling so slow AI calls never block job polling.
- Live **page previews** + downloads for PDF / CBZ / report JSON, job history, **cancel running jobs**.
- Full **settings editor** (AI, translation, render, branding, dream) with validation and env-key protection, plus **global glossary editor** and stats strip.
- Completely redesigned responsive bilingual EN/FA interface (RTL aware, keyboard accessible, reduced-motion friendly).

**Dream mode**
- Mines `TODO`/`FIXME`/`XXX`/`HACK` comments from source code in addition to notes/TODOs/pins.
- External agents run with **sanitized environment** (KUMO secrets, git/GitHub/publish tokens and cloud credentials stripped), mandatory safety rules appended to the prompt, and deadline-aware per-task timeouts.
- Morning report now includes local checkpoint (commit) counts.

**Under the hood**
- 25 unit/integration tests (TM, glossary, ComicInfo/PDF metadata, corrective parsing, UI config validation, Dream sanitizer, shell-quote-safe prompt passing & code TODO mining, atomic writes, ...).
- Release automation: Linux binary is now **statically linked (x86_64-unknown-linux-musl)** so it runs on any Linux distro regardless of glibc version; Windows build remains MSVC x86_64. Each release binary is smoke-tested (`--version`) during the build.
- `kumo --version` → 0.2.0.

## v0.1.0 — 2026-12-17

- Initial public release of **KUMO Studio** in Rust (Linux + Windows).
- Vision-AI or sidecar annotation pipeline; context-aware translation with Persian scanlation style guide & glossary.
- Pure-Rust Persian shaping/rendering (Vazirmatn, Lalezar, Noto Nastaliq Urdu), stroke-only diffusion cleanup, glass narration plates, contrast-aware colours, procedural end page.
- PDF + CBZ packaging, offline `demo`, bilingual EN/FA CLI & local web dashboard.
- `doctor` / `ask` AI debugging companion.
- `dream` mode (sleepytoken-inspired): idea mining, AI specs, external agent runner, git checkpoints, morning report.
