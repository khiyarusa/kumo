# KUMO Multi-Series Production Pipeline

Generalized, resumable pipeline for publishing translated **manhwa / manga / novels** with KUMO:
extraction/OCR → preparation → parallel ultra translation → QA → render → Telegram DB channel + Cloudflare D1 + GitHub archive.

It is series-agnostic: each series is described by `series/<series-id>/series.json` plus its
`glossary.toml` and `story-bible.md`. Manuals, manhwa and novels all use the same runner.

## Layout

```
series/<id>/series.json      series metadata (id, title, type, source, hashtag, folder, caption)
series/<id>/glossary.toml    KUMO glossary + extra style rules
series/<id>/story-bible.md   characters/world/continuity bible
pipeline/
  common.py                  config loader, KURU client, chapter keys/order helpers
  source_direct.py           direct source downloaders (MangaPill, MangaRead, TopManhua chapter list/pages/CDN images)
  filters.py                 credits/SFX/meta/hallucination filters + text merge helpers
  extract_comic.py           comic/manga/manhwa extractor (full pages or sliced sources)
  alt_source.py              fallback extractor for chapters replaced by ad placeholders (manhwa18)
  extract_alt.py             CLI for the fallback extractor / manual chapter repair
  prepare_comic.py           KUMO input builder (slice stitching + OCR band voting + filters)
  extract_novel.py           novel chapter extractor (KURU novel source or local chapter files)
  runner.py                  parallel run orchestrator (extract/translate/render/publish)
  publish.py                 Telegram + D1 + index.json + GitHub archive publisher
  offload_worker.py          bounded remote OCR/prepare worker (helper hosts; --reverse/--push-main)
  pull_worker.py             pulls completed prepared chapters from an offload helper to the main host
  helper_sync.py             SSH/tar push/pull helpers for helper host -> main host sync
  helper_worker.py           helper roles: descending extraction + delegated translate/render
  queue_runner.py            automatic next-series orchestrator (main host)
  queue.json                 series queue order, e.g. ["tbate", "jjk", "solo-leveling"]
  tests/                     offline unit tests
```

Runtime layout per series (created automatically, safe for multiple series):

```
work/<series>/mytrans/ch<key>/...   chapter workspace, KUMO input/out, markers
data/<series>/kumo-home/tm.json     per-series master translation memory
data/<series>/state.json            live state (workers/frontier/last report)
data/<series>/published.json        published chapter tracker
```

`key` is the chapter number as a string, including decimals (`1`, `175.10`, `188.5`).
KURU chapter order is preserved (specials such as 175.5 … 175.19 sit in reading order).
Archive files use zero-padded integers (`Chapter 001 - fa.pdf`) or decimal labels
(`Chapter 175.10 - fa.pdf`).

## Series configuration

`series/<id>/series.json`:

```json
{
  "id": "tbate",
  "kind": "comic",
  "type": "Manhwa",
  "title_en": "The Beginning After The End",
  "title_fa": "آغاز پس از پایان",
  "aliases": ["The Beginning After The End", "TBATE", "آغاز پس از پایان"],
  "status": "Hiatus",
  "total_chapters": 275,
  "hashtag": "#TBATE",
  "caption_template": "#TBATE #Chapter_{label}\nThe Beginning After The End — Chapter {label}",
  "folder": "The Beginning After The End",
  "source": "thunderscans",
  "source_id": "the-beginning-after-the-end",
  "glossary": "glossary.toml",
  "bible": "story-bible.md",
  "extraction": {"mode": "auto", "max_page_height": 10500, "ocr_concurrency": 4, "download_concurrency": 6},
  "translation": {"quality": "ultra", "workers": 16}
}
```

- `kind`: `comic` (manhwa/manga/manga-image sources) or `novel`.
- `type`: display type (`Manhwa`, `Manga`, `Novel`).
- `source` / `source_id`: KURU source and series id for comics; for novels either a KURU novel
  source or `local_chapters_dir` (a folder of `.txt/.md/.html/.epub` chapters sorted naturally).
- `extraction.mode`: `auto` (default: detected per chapter), `slices`, or `full`.
- `extraction.ocr_band_height` / `ocr_band_step`: band geometry for sliced sources (defaults 8500 / 5500).
- `translation.workers` (16) and `translation.render_workers` (1): parallel chapter workers and
  local render workers on main host (override with `--workers` / `KUMO_RENDER_WORKERS`).
- `render`: KUMO `[render]` overrides patched into the per-series home config (`style_preset`
  `manhwa`/`manga`/`literary`, `auto_condense`, `max_lines_normal`).
 - `delegation`: deterministic split for optional helper translate/render workers: `odd`, `even`, or
  `modN:R` (e.g. `mod8:0` = every 8th chapter goes to a helper host). Helper-rendered chapters arrive
  with `render.done`; the publisher stays strictly ordered.
- **Direct source downloads (no KURU proxy)**: for `source: "mangapill"`, `"mangaread"`,
  `"topmanhua"` or `"vortex"` series (JJK, Chainsaw Man, Solo Leveling, The Ancient Sovereign of
  Eternity, …), chapter lists, chapter page URLs and page images are fetched directly from the
  source site/CDN by `source_direct.py` (`KUMO_DIRECT_DOWNLOAD=0` disables this and falls back to
  KURU). Combined with `KUMO_OCR_BACKEND=vlm` extraction needs no KURU account or API at all;
  only source pages/OCR are direct, translation/TM/glossary/QA are unchanged. `source_id` is
  the source series path: MangaPill `2085/jujutsu-kaisen`, `723/chainsaw-man`; MangaRead slug
  `solo-leveling-manhwa`; TopManhua slug `the-ancient-sovereign-of-eternity`; Vortex Scans slug
  `the-ancient-sovereign-of-eternity`. MangaRead and TopManhua use the same Madara-theme parser
  (list items may be `<li>` or `<div>`, attributes single- or double-quoted). Chapter ids may be
  absolute URLs from different providers and are dispatched by host. MangaDex at-home is supported
  for one-off chapter overrides (`https://mangadex.org/chapter/<uuid>`; API needs a non-browser
  User-Agent).
- **Hybrid sources & filtering**: `series.json` may define `skip_chapters` (e.g. `["0"]` promo
  entry), `source_fallback: {"source", "source_id", "chapters": [...], "overrides": {key: url}}`
  to fill missing chapters or replace locked/latest ones from a second provider, and override any
  chapter key with an explicit chapter URL from any supported adapter. Both runner and offload
  worker use the same merged list.
- **Tall webtoon strips**: MangaRead/manhwa sources serve very tall strips (often 720×5000…
  15000 px). Configure `"mode": "slices"`, `"max_page_height": 10500`, and small VLM-friendly
  OCR bands, e.g. `"ocr_band_height": 2400`, `"ocr_band_step": 1500` (overlap so bubbles cut
  at band edges are re-read whole and merged). The slicer scales all images to the dominant
  source width, so one wide credit/banner page cannot upscale the whole chapter.
- `KUMO_OCR_BACKEND=vlm`: use the multimodal tokenrouter model (DeepSeek V4.1 Flash free,
  `VLM_API_KEY`) as an OCR/box backend for OCR bands and full pages instead of KURU Pro OCR.
  Used automatically for gap/fallback extraction when KURU `/api/pctr` is busy/unavailable;
  tall bands are downscaled to 2400px before the vision call and boxes are mapped back to
  original pixel coordinates. Output schema is identical to KURU OCR (bubbles + boxes + text).
  HTTP 429 rate limits are retried with `Retry-After`-aware backoff. The prompt also captures
  chapter title banners, bullet lists, notes, captions and bonus/extra strip titles. For full
  pages, `prepare_comic.py` snaps each bubble box to the actual enclosed paper component (tail
  trimmed) and distinguishes oval speech bubbles from rectangular caption boxes; free text on
  light backgrounds is rendered as rectangle-fitted `free` text while dark white-on-black captions
  stay narration plates. Duplicate readings are merged by normalised text + box proximity.
  Speech bubbles use inscribed-ellipse fitting with a word-split guard; the renderer's light-paper
  cleaner detects leaked/open bubble interiors and never erases surrounding art. Series configs
  can set `"render": {"colored_shouts": false}` for consistent black manga lettering.
- `fallback`: optional alternate provider for placeholder chapters, e.g.
  `{"provider": "manhwa18", "series_url": "https://manhwa18.cc/webtoon/...", "referer": "https://manhwa18.cc/"}`.
  `extract_comic.py` detects ad-only card pages or a dead/1×1/corrupt primary page automatically and
  runs `alt_source.py` instead (the failed chapter is retried by the offload worker).

## How extraction works

### Comics / manga / manhwa (`extract_comic.py` + `prepare_comic.py`)

1. Fetch chapter list/pages from the source and download images (validated with Pillow; tiny blank
   WebP pages are accepted — only invalid headers are rejected). MangaPill and MangaRead series
   download directly (chapter list → chapter page → CDN image); other sources go through KURU.
2. Auto-detect layout per chapter:
   - **long pages**: each source image is a page; full-page OCR via KURU Pro AI;
   - **sliced pages** (e.g. Thunderscans short strips): slices are stitched locally into tall
     strips. Overlapping OCR bands (8500px tall, 5500px step, plus two alternate top/bottom bands)
     are built from the stitched slices and sent to `/api/pctr` as inline JPEG images. Bubbles that
     cross source slice seams are therefore read whole; overlapping readings are merged by majority
     vote/longest complete text, favouring non-edge-cut readings.
3. Clean the text boxes: the stitcher places KUMO page boundaries only at clean cuts in the stitched
   strip (slice seams or gaps between text boxes, preferring >=40px clearance so spiky bubble halos
   and panel edges are never cut) and groups up to `max_page_height`; images are saved as JPEG
   quality 93 (optionally downscaled to `extraction.render_width`) with normalised 0..1000
   sidecars. Every output page is then passed through `snap_and_promote`:
   single-bubble VLM boxes snap to an *inset* of the actual enclosed paper component (tail
   trimmed; staying inside the paper keeps KUMO's paper-colour estimate on the bubble and its
   cleanup away from the outline), rectangular light boxes become rectangle-fitted `free` text,
   and dark/busy speech bubbles become opaque narration plates with modest padding. Merged
   components that contain another annotation's text (overlapping bubbles) keep their own VLM /
   local-OCR boxes, and overlapping final boxes are trimmed apart, preserving the smaller bubble
   so no two translations are ever drawn on top of each other. If a VLM box misses its bubble or
   shifts too far, local RapidOCR (optional dependency, installed on the offload helper) re-locates
   the text lines on a crop around the box and trigram matching picks the correct lines. Local OCR
   is only spent on mixed/uncertain boxes (clean light/dark VLM boxes are trusted), and repeated
   tiled system/effect banners such as `DEFEATED ... IN ONE HIT!` are left as original artwork
   instead of overlapping plates. Cover/credit pages are never auto-dropped (they often share the
   5000px image with the opening story panel); Tapas/Kuaikan credits, content-advisory lines and
   meta text boxes are filtered.
4. KUMO's `paper_background` samples the central part of each text box (not an outward pad), so a
   bubble on dark artwork no longer gets a polluted paper colour that turned cleanup into a flat
   rectangle; bubble outlines and gradients stay intact.
4. Filters remove scanlation credits (including `Color by:` / `QC by:` / `Editors:` /
   `Designers:` / production-manager credit blocks), title-page meta, patreon/discord/update
   notices, SFX/art lettering, gibberish and OCR hallucinations while keeping story dialogue and
   system text.

Long-series disk backpressure: offload workers stop extracting new chapters while `OFFLOAD_MAX_DONE`
(default 40) prepared chapters are waiting, pullers only import up to `KUMO_PULL_MAX_BACKLOG`
(default 30) locally prepared chapter dirs, and the helper's prepared dir + done marker are consumed
right after a validated import. `render.quality` can be lowered per series (The Ancient Sovereign of
Eternity uses 80) to keep multi-hundred-chapter archive growth inside disk limits.

Production reliability: QA / min-font findings are logged as non-blocking warnings (`qa_warnings.json`, `render_warnings.json`) so an autonomous queue never stalls on an edge case; extraction offload workers requeue transient failures with backoff; `cleanup_published.sh` (run as a systemd user service) removes published chapter work dirs to bound disk usage; helpers are optional (`delegation` can be `none`).

Translation-memory fuzzy matching only accepts punctuation/spacing/elongation differences (same
word tokens), never word or name substitutions. Render/dedup QA gates treat external blocking
issues as blockers while tolerating KUMO's internal duplicate-only `qa_remaining`; render-only helper
workers disable AI `auto_shorten` so a network stall can never freeze a chapter render. The queue
orchestrator stops stale OCR offload units on the helper host before starting the next series.

### Novels (`extract_novel.py`)

KUMO's `novel` engine handles EPUB/TXT/MD/HTML. The extractor either:
- downloads chapter paragraphs from a KURU novel source (`/s/<source>/text`), or
- copies a local chapter file from `local_chapters_dir` (config only, no KURU needed).
The runner then calls `kumo novel <chapter> -o <out> --formats pdf --quality ultra` with the same
glossary, story bible and per-series translation memory, and publishes the resulting PDF through
the same publisher/D1/index/archive flow.

## Running

```bash
# main host (comics): local extraction + parallel translation/render/publish
python3 pipeline/runner.py --series tbate --workers 16 --quality ultra

# stage / dry-run single chapter without publishing
python3 pipeline/runner.py --series tbate --chapters 1 --workers 1 --external-extract --no-publish --mock

# novel series (local chapters folder; or KURU novel source)
python3 pipeline/runner.py --series my-novel --workers 4 --quality ultra

# manual extraction/preparation helpers
python3 pipeline/extract_comic.py --series tbate --chapter 175.10
python3 pipeline/prepare_comic.py --series tbate --chapter 175.10
python3 pipeline/publish.py --series tbate --chapter 1 --pdf path/to/chapter.pdf --dry-run
```

Runner markers per chapter: `extract.ok`, `extract.json`, `prepare.ok`, `prepare.json`,
`translate.done`, `qa.json`, `render.done`, `publish.done`. Interrupted runs resume from the
per-page KUMO cache and markers; publishing is strictly in series order.

## Offload helper with a hard RAM cap

`offload_worker.py` runs extraction + preparation only (Pillow + requests + network to KURU) and
writes done markers under `work/<series>/done/ch<key>.ok`. `pull_worker.py` watches those markers
over SSH and atomically imports prepared chapters into the main host.

Recommended systemd user units:

- Offload helper `kumo-offload.service`:
  `MemoryMax=950M`, `MemoryHigh=750M`, `MemorySwapMax=128M`, `CPUQuota=100%`, `Nice=10`
  (observed peak for 2 chapter workers ≈ 280 MB).
- Main host `kumo-<series>-pull.service`: `MemoryMax=64M`.
- Main host `kumo-<series>.service`: `MemoryMax=700M`, `MemoryHigh=600M`, `MemorySwapMax=384M`,
  `CPUQuota=140%`, `Nice=10`.

## Multi-server layout

- **Main host**: `kumo-<series>.service` runner (translate workers, renderer, ordered publisher),
  `kumo-<series>-pull.service` (offload helper puller), and `kumo-queue.service` queue orchestrator. `queue_runner.py` watches `state.json` and, when
  the active series reaches `status=finished`, stops its puller and starts the next series' runner,
  puller and offload helper unit automatically.
- **Offload helper** (extraction helper): `offload_worker.py --series <id> --workers 2
  --page-concurrency 4` walks chapters ascending; one pre-created `kumo-offload-<series>.service`
  per queued series (started by the queue orchestrator). Set `KUMO_HELPER_SSH` on the main host.
- **Render helpers (optional)**: rendering is CPU-heavy, so helper machines can run
  `render_worker.py` (e.g. `kumo-render-helper.service` with `MemoryHigh=360M`, `MemoryMax=520M`).
  They claim already-translated chapters from the shared `work/<series>/render_claims/` queue
  (atomic mkdir + `owner` file + stale TTL, shared with the local runner's renderers), pull
  prepared input + annotation cache over SSH, render from cache with the local KUMO binary,
  append the end page, and push the PDF + `render.done` back atomically. Each helper uses its own
  SSH key to the main host (`KUMO_MAIN_HOST`, `KUMO_MAIN_KEY`, `KUMO_MAIN_BASE`) and needs `pymupdf`.
- **Translate helper (optional 2 vCPU host, systemd user units with hard caps)**:
  - `kumo-helper-extract.service` (`HELPER_EXTRACT_WORKERS=1`, `HELPER_PAGE_CONCURRENCY=2`, `MemoryMax=320M`,
    `CPUQuota=120%`, `Nice=15`): `helper_worker.py extract` runs `offload_worker --reverse
    --push-main`, extracting the tail of the active series and pushing prepared chapters
    atomically to the main host (raw slices never leave the helper).
  - `kumo-helper-translate.service` (`HELPER_TRANSLATE_WORKERS=3`, `MemoryMax=780M`, `CPUQuota=170%`,
    `Nice=8`): `helper_worker.py translate` claims odd prepared chapters on main host
    (`work/<series>/helper_claims/ch<key>` with 45-min stale-claim TTL), pulls them, translates with
    the helper's own OpenCode tokenrouter key (read at runtime from the local OpenCode config, never
    printed or committed), runs QA, renders, appends the end page and pushes PDF + markers back
    (`render.done` written last atomically).
  - Both helper roles follow `queue.json` and switch to the next series when the active series'
    `state.json` on the main host reports `finished`.

Image notes: extension must match real bytes (sources sometimes serve PNG/WebP under `.jpg`
URLs). `extract_comic.py` sniffs magic bytes and `prepare_comic.py` re-homes/re-encodes pages
accordingly, verifying the magic before KUMO ever sees the input.

## Performance notes (v0.8.x)

- Whole-chapter cross-page translation batching (v0.8.2) + `[ai] disable_thinking = true`
  (v0.8.3) remove hidden reasoning tokens from thinking models and cut LLM calls/prompt tokens
  by an order of magnitude without changing the ultra passes.
- Balanced delegation (`mod8:0`): ~1/8 of chapters can be translated+rendered on a helper host, the
  rest by the main host; helpers render additional ready chapters from the shared render queue.
- Extraction can be split ascending on the offload helper and descending on another helper
  (`--reverse --push-main`), coordinated through `queue.json` and per-series state.
- Placeholder/dead source pages automatically fall back to `manhwa18` (`alt_source.py`) with
  patient retries; KURU `pc_busy` OCR retries use short polling.
- `KUMO_OCR_BACKEND=vlm` switches OCR to a multimodal OpenAI-compatible model (e.g. DeepSeek
  V4.1 Flash on tokenrouter, `VLM_API_KEY`), for both stitched bands and full manga pages.

## Quality gates

- KUMO ultra mode: draft → fidelity audit → editor review → critique/revise → back-translation
  check → heuristic QA + targeted repair (2 rounds). Since v0.8.2 the whole chapter is translated
  as one cross-page batch (60-bubble chunks) instead of per page, cutting repeated prompt/glossary/
  bible input tokens by ~10× while keeping the same ultra passes and full-chapter context.
- Runner external QA runs `kumo qa` over the chapter cache. Blocking issues stop the series for
  supervision; benign `duplicate` warnings (same address repeated in two bubbles) are logged and
  recorded in `qa_duplicate_warnings.json`.
- Render gate blocks on remaining QA issues or `min_font` below `translation.min_font_floor`
  (default 9px); chapters rendered from cache with `--translate-only` earlier are re-rendered from
  cache with the installed binary.
- Publisher updates Telegram DB channel, Cloudflare D1 (`series` + `chapters` upsert), `index.json`
  and the GitHub archive in one atomic flow; `--replace` deletes the old Telegram message first.
