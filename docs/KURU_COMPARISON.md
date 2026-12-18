# KUMO vs the old KURU pipeline

Before KUMO, the Solo Leveling channel ran on a Python + KURU Pro + Node/Cloudflare bot pipeline in this workspace (`kumo/` folder, kept untouched). This page compares the two honestly using measurements from this machine and the old pipeline's own logs.

## At a glance

| | Old KURU pipeline | KUMO Studio v0.3.0 |
| --- | --- | --- |
| Runtime | Python 3 scripts (~1,800 lines in the core files) + Node bot + Cloudflare Worker + systemd service | **One static native binary** (~7.8 MB Linux musl, ~7.2 MB Windows exe), zero runtime installs |
| Extraction | Remote **KURU Pro AI server** + CDN image fetching; one request per small page piece; server outages block the whole pipeline | Vision-capable OpenAI-compatible model on overlapping page slices (~1.9× width) with merge/dedupe + corrective retries, **or sidecar JSON/cache with zero AI calls** |
| Translation | Whole-chapter JSON attempts; repeated failures → chunk fallback; model fixed to the KURU setup | Batched (≤60 bubbles) with **corrective retries, TM reuse, glossary, page history, review pass, auto-shorten**; any chat model / endpoint |
| Series support | Hard-coded Solo Leveling data model & bot publishing | Any series via folders/`glossary.toml`; `kumo series` batch; novels via `kumo novel` |
| Typesetting | PIL-based custom renderer | Pure-Rust `cosmic-text` shaping, auto-fit, **rotation**, contrast halo, stroke diffusion inpaint, glass plates, procedural aura end page |
| Outputs | PDF only (for the channel bot) | **PDF** (primary), CBZ + ComicInfo.xml, JPG pages, **webtoon long strips**, **EPUB 3**, Markdown, TXT, JSON reports |
| Novels / light novels | Not supported | Full pipeline: EPUB/TXT/MD/HTML → A4 PDF + EPUB 3 + MD + TXT |
| AI agents / automation | Channel-specific scripts | **MCP server (16 tools)**, `--json` reports, Dashboard v3, TUI menu |
| Platforms | Linux server only | Linux (static) + Windows (native pickers, installer, Studio shortcut) |
| Secrets & safety | `.env` with bot tokens; scraping/publishing automation | Keys local/redacted, env-only keys never persisted; Dream sandbox/sanitized agent env; no scraping or auto-publishing |

## What the old logs showed

From `kumo/mytrans/auto.log` and `kumo/mytrans/ch129` on this machine:

- **12,039 log lines**, **567 LLM calls**, **466 lines mentioning failures** across the log history (retries, "empty/non-string item", fallback paths).
- Chapter 129: extraction + translation logged over **484 seconds (~8 minutes)** for **17 pages / 170 pieces**, then a separate local render step; final PDF **16.5 MB for 18 pages (~0.92 MB/page)**.
- Chapter 130: **30 pages / 142 pieces**, **450 log lines**, **325 failure mentions** ("whole-chapter attempt 3 failed … falling back to chunked translation …").
- Extraction depended on the KURU server; when it went offline the pipeline stalled waiting for extraction.

Exact page-by-page wall time also depends on the remote KURU server, which is not under our control — hence the focus on reliability and local CPU efficiency below.

## Local CPU benchmark (identical synthetic chapter)

Fixture: 6 pages × 800×1400, 18 pre-translated bubbles on sidecars (no API calls, `--mock`, no end page), formats `pdf,cbz,pages`, run with the release binaries on the same machine under normal load (`/usr/bin/time -v`):

| Binary | Wall time | User CPU | System CPU | Peak RSS | PDF size |
| --- | --- | --- | --- | --- | --- |
| KUMO v0.2.0 (before v0.3 optimisations) | 3.38–3.45 s | 1.74–1.79 s | 0.23–0.24 s | 26.2 MB | 1.26 MB |
| **KUMO v0.3.0** | **2.99–3.19 s** | **1.63–1.73 s** | **0.13–0.14 s** | **21.6–21.7 MB** | 1.30 MB |

- **~10% faster wall time**, lower CPU, and **~18% lower peak memory** despite adding rotation support, busy-artwork analysis, two auto-shorten rounds and Persian digit localisation.
- Peak memory was reduced mainly by not cloning the full RGBA page for auto-shorten and by reusing the dominant-colour measurement instead of scanning each bubble region two extra times; inpaint diffusion now visits only masked pixels with reusable buffers.
- Long-strip export adds ~22 MB peak RSS and ~1.6 s for the 6-page fixture (`pdf,cbz,pages,long`), including decoding and merging pages into `ch-fa-long.jpg` (1.28 MB); the end page is excluded.

### Novel benchmark (v0.3.0 release, mock translation)

2 chapters / 7 paragraphs / 4 rendered pages, formats `pdf,epub,md,txt,pages`:

- Wall time **3.4–4.4 s**, peak RSS **67 MB**.
- Outputs: A4 **PDF 814 KB** (cover + 3 content pages), **EPUB 390 KB** (fonts + cover embedded), MD/TXT, preview JPGs.
- With a real API on the same story, title batching reduced API calls from 5 to 3 (one title batch + 2 chapter batches); the first run translated 6 paragraphs in ~41 s wall including network/model latency (API-bound, not local CPU).

## Correctness & robustness checks

- **37 unit/integration tests** (TM, glossary, corrective parsing, PDF/CBZ/ComicInfo, EPUB roundtrip, novel splitting/pipeline, MCP protocol, TUI, natural sort, long strip packing, UI config validation, Dream env sanitizer & prompt substitution, …), `cargo clippy -D warnings` clean, CI on Ubuntu + Windows.
- **42 real-browser UI checks** (Playwright): real API manga translation with long-strip preview/download, real API novel translation to PDF/EPUB/MD with inline page previews, onboarding demo without API key, settings/glossary persistence, env-key protection, language switch RTL, mobile overflow, error-free console.
- Real API checks on this machine: translation memory reused 3/4 lines without AI; glossary terms (`گارد`, `پدیده`, `کائل`, `لنا`, `اورا`) applied verbatim; Persian digits normalised; Dream AI picker built a full spec; Dream agent environment stripped `KUMO_API_KEY`/`GH_TOKEN` (0 leaks) with shell-quote-safe prompt passing.
- Old pipeline failures seen in logs (non-string items, stalled KURU server, hundreds of retries) are directly addressed by corrective retries, batch halving, cached/resumable state, TM and sidecar/cache-only offline paths.

## Where the old pipeline still had an edge

- It was wired to the channel's **auto-publish bot** (MCP/Telegram workflow). KUMO deliberately does **not** scrape sites, auto-publish, or operate bots — output is local files you review and publish yourself.
- Its Solo Leveling aura refresh scripts were tuned to one series' assets; KUMO generates a **procedural aura** and end page that are configurable (team, channel, creator, custom end-page image, title, note) and ship no copyrighted art.

## Verdict

For translating any manga, manhwa, webtoon or novel — including the original Solo Leveling workflow — KUMO v0.3.0 is the better tool: **faster and far more reliable to a finished chapter, dramatically more flexible in inputs/outputs, usable on Windows and Linux, and callable directly by AI agents**, with no dependency on a separate KURU server. The old pipeline only remains useful as the channel's publishing bot; nothing in it was modified.
