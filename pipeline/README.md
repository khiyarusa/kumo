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
  prepare_comic.py           KUMO input builder (slice stitching + OCR band voting + filters)
  extract_novel.py           novel chapter extractor (KURU novel source or local chapter files)
  runner.py                  parallel run orchestrator (extract/translate/render/publish)
  publish.py                 Telegram + D1 + index.json + GitHub archive publisher
  offload_worker.py          bounded remote OCR/prepare worker (e.g. app-01)
  app01_pull.py              pulls completed prepared chapters to the main host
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

## Quality gates

- KUMO ultra mode: draft → fidelity audit → editor review → critique/revise → back-translation
  check → heuristic QA + targeted repair (2 rounds).
- Runner external QA runs `kumo qa` over the chapter cache. Blocking issues stop the series for
  supervision; benign `duplicate` warnings (same address repeated in two bubbles) are logged and
  recorded in `qa_duplicate_warnings.json`.
- Render gate blocks on remaining QA issues or `min_font` below `translation.min_font_floor`
  (default 9px); chapters rendered from cache with `--translate-only` earlier are re-rendered from
  cache with the installed binary.
- Publisher updates Telegram DB channel, Cloudflare D1 (`series` + `chapters` upsert), `index.json`
  and the GitHub archive in one atomic flow; `--replace` deletes the old Telegram message first.
