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
  filters.py                 credits/SFX/meta/hallucination filters + text merge helpers
  extract_comic.py           comic/manga/manhwa extractor (full pages or sliced sources)
  alt_source.py              fallback extractor for chapters replaced by ad placeholders (manhwa18)
  extract_alt.py             CLI for the fallback extractor / manual chapter repair
  prepare_comic.py           KUMO input builder (slice stitching + OCR band voting + filters)
  extract_novel.py           novel chapter extractor (KURU novel source or local chapter files)
  runner.py                  parallel run orchestrator (extract/translate/render/publish)
  publish.py                 Telegram + D1 + index.json + GitHub archive publisher
  offload_worker.py          bounded remote OCR/prepare worker (app-01 or Moz; --reverse/--sync-catcher)
  app01_pull.py              pulls completed prepared chapters from app-01 to the main host
  moz_sync.py                SSH/tar push/pull helpers for the Moz helper server
  moz_worker.py              Moz roles: descending extraction + delegated odd-chapter translate/render
  queue_runner.py            automatic next-series orchestrator (catcher-proud)
  queue.json                 series queue order, e.g. ["tbate", "jjk", "chainsaw-man"]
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
  local render workers on catcher-proud (override with `--workers` / `KUMO_RENDER_WORKERS`).
- `render`: KUMO `[render]` overrides patched into the per-series home config (`style_preset`
  `manhwa`/`manga`/`literary`, `auto_condense`, `max_lines_normal`).
- `delegation`: deterministic split for the Moz translate+render workers: `odd`, `even`, or
  `modN:R` (e.g. `mod8:0` = every 8th chapter goes to Moz, balanced against 22 local + 3 Moz
  workers). Moz-rendered chapters arrive with `render.done`; the publisher stays strictly ordered.
- `KUMO_OCR_BACKEND=vlm`: use the multimodal tokenrouter model (DeepSeek V4.1 Flash free,
  `VLM_API_KEY`) as an OCR/box backend for OCR bands and full pages instead of KURU Pro OCR.
  Used automatically for gap/fallback extraction when KURU `/api/pctr` is busy/unavailable;
  tall bands are downscaled to 2400px before the vision call and boxes are mapped back to
  original pixel coordinates. Output schema is identical to KURU OCR (bubbles + boxes + text).
- `fallback`: optional alternate provider for placeholder chapters, e.g.
  `{"provider": "manhwa18", "series_url": "https://manhwa18.cc/webtoon/...", "referer": "https://manhwa18.cc/"}`.
  `extract_comic.py` detects ad-only card pages or a dead/1×1/corrupt primary page automatically and
  runs `alt_source.py` instead (the failed chapter is retried by the offload worker).

## How extraction works

### Comics / manga / manhwa (`extract_comic.py` + `prepare_comic.py`)

1. Fetch chapter list/pages from KURU and download source images (validated with Pillow; tiny blank
   WebP pages are accepted — only invalid headers are rejected).
2. Auto-detect layout per chapter:
   - **long pages**: each source image is a page; full-page OCR via KURU Pro AI;
   - **sliced pages** (e.g. Thunderscans short strips): slices are stitched locally into tall
     strips. Overlapping OCR bands (8500px tall, 5500px step, plus two alternate top/bottom bands)
     are built from the stitched slices and sent to `/api/pctr` as inline JPEG images. Bubbles that
     cross source slice seams are therefore read whole; overlapping readings are merged by majority
     vote/longest complete text, favouring non-edge-cut readings.
3. Clean the text boxes: the stitcher places KUMO page boundaries only at *clean seams* (no bubble
   touches/crosses the seam) and groups slices up to `max_page_height`; images are saved as JPEG
   quality 93 with normalised 0..1000 sidecars.
4. Filters remove scanlation credits, title-page meta, patreon/discord/update notices, SFX/art
   lettering, gibberish and OCR hallucinations while keeping story dialogue and system text.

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

## Offload server (app-01) with hard RAM cap

`offload_worker.py` runs extraction + preparation only (Pillow + requests + network to KURU) and
writes done markers under `work/<series>/done/ch<key>.ok`. `app01_pull.py` watches those markers
over SSH and atomically imports prepared chapters into the main host.

Recommended systemd user units:

- app-01 `kumo-offload.service`:
  `MemoryMax=950M`, `MemoryHigh=750M`, `MemorySwapMax=128M`, `CPUQuota=100%`, `Nice=10`
  (observed peak for 2 chapter workers ≈ 280 MB).
- main host `kumo-tbate-pull.service`: `MemoryMax=64M`.
- main host `kumo-tbate.service`: `MemoryMax=700M`, `MemoryHigh=600M`, `MemorySwapMax=384M`,
  `CPUQuota=140%`, `Nice=10`.

## Multi-server layout

- **catcher-proud** (main host): `kumo-<series>.service` runner (16 translate workers, renderer,
  ordered publisher; `MemoryMax=700M`), `kumo-<series>-pull.service` (app-01 puller, 64M), and
  `kumo-queue.service` queue orchestrator (64M). `queue_runner.py` watches `state.json` and, when
  the active series reaches `status=finished`, stops its puller and starts the next series' runner,
  puller and app-01 offload unit automatically.
- **app-01** (extraction helper, `MemoryMax=950M`): `offload_worker.py --series <id> --workers 2
  --page-concurrency 4` walks chapters ascending; one pre-created `kumo-offload-<series>.service`
  per queued series (started by the queue orchestrator).
- **Render offload (Moz + app-01)**: rendering is CPU-heavy, so both helpers also run
  `render_worker.py` (`kumo-moz-render.service` on Moz, `kumo-render.service` on app-01,
  `MemoryMax=340M`, `CPUQuota=150%`). They claim already-translated chapters from the shared
  `work/<series>/render_claims/` queue (atomic mkdir + `owner` file + stale TTL, shared with the
  local runner's renderers), pull prepared input + annotation cache over SSH, render from cache
  with the local KUMO binary, append the end page, and push the PDF + `render.done` back
  atomically. Helper hosts support their own SSH key to catcher-proud; app-01 needs `pymupdf`.
- **Moz** (2 vCPU helper, systemd user units with hard caps):
  - `kumo-moz-extract.service` (`MOZ_EXTRACT_WORKERS=2`, `MOZ_PAGE_CONCURRENCY=2`, `MemoryMax=560M`,
    `CPUQuota=140%`, `Nice=12`): `moz_worker.py extract` runs `offload_worker --reverse
    --sync-catcher`, extracting the tail of the active series and pushing prepared chapters
    atomically to catcher-proud (raw slices never leave Moz).
  - `kumo-moz-translate.service` (`MOZ_TRANSLATE_WORKERS=3`, `MemoryMax=780M`, `CPUQuota=170%`,
    `Nice=8`): `moz_worker.py translate` claims odd prepared chapters on catcher-proud
    (`work/<series>/moz_claims/ch<key>` with 45-min stale-claim TTL), pulls them, translates with
    Moz's own OpenCode tokenrouter key (read at runtime from the local OpenCode config, never
    printed or committed), runs QA, renders, appends the end page and pushes PDF + markers back
    (`render.done` written last atomically).
  - Both Moz roles follow `queue.json` and switch to the next series when the active series'
    `state.json` on catcher-proud reports `finished`.

Image notes: extension must match real bytes (sources sometimes serve PNG/WebP under `.jpg`
URLs). `extract_comic.py` sniffs magic bytes and `prepare_comic.py` re-homes/re-encodes pages
accordingly, verifying the magic before KUMO ever sees the input.

## Performance notes (v0.8.x)

- Whole-chapter cross-page translation batching (v0.8.2) + `[ai] disable_thinking = true`
  (v0.8.3) remove hidden reasoning tokens from thinking models and cut LLM calls/prompt tokens
  by an order of magnitude without changing the ultra passes.
- Balanced delegation (`mod8:0`): ~1/8 of chapters are translated+rendered on Moz, the rest by
  catcher-proud; helpers render additional ready chapters from the shared render queue.
- `CPUQuota=200%` on catcher-proud (2 vCPU), 16 translate workers, 1 local renderer; extraction
  is split ascending on app-01 and descending on Moz (`--reverse --sync-catcher`).
- Placeholder/dead source pages automatically fall back to `manhwa18` (`alt_source.py`) with
  patient retries; KURU `pc_busy` OCR retries use extended backoff.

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
