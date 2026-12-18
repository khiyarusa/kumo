# KUMO Translation & Typography Guide

## Pipeline

1. **Annotations** — each page is either loaded from `<output>/_cache/annotations` (unless `--force`), from a `<stem>.json` sidecar, or annotated by the configured `vision_model`. Pages that need vision are prefetched **in parallel** before translation (`ai.vision_concurrency`, default 2). Tall webtoon pages are sliced into overlapping bands (`~1.9× width`), analyzed separately with corrective retries; if a tall slice keeps failing it is **split recursively into overlapping halves** instead of failing the chapter. Boxes are shifted to full-page 0..1000 coordinates, sanitised (reversed boxes fixed, degenerate/junk entries dropped, rotation clamped ±45°, kinds normalised) and deduplicated by text+overlap+centroid distance. `--annotations-only` stops after writing the cache.
2. **Translation (quality engine, v0.4)** — bubbles on a page without a translation are first looked up in the **translation memory** (exact normalised match, then a conservative fuzzy match for ≥ 12-char lines of the same kind/target). The rest are translated in batches of up to 60 with the KUMO style guide (below), series glossary, `extra_rules`, optional **story bible** (`story-bible.md`), look-ahead source lines from the next page, rolling history of earlier lines, and tone (`colloquial`/`formal`). Failed batches split in half recursively; invalid replies (wrong count/shape, Persian guillemets instead of JSON quotes) trigger corrective retries. Quality modes add further stages (see [QUALITY.md](QUALITY.md)):
   - `fast`: draft only.
   - `balanced` (default): draft → heuristic **QA** → targeted repair of flagged lines (`untranslated`, `glossary_missing`, `numbers_missing`, `retained_english`, `too_long`/`too_short`, `duplicate`).
   - `high`: draft → **fidelity audit** (meaning corrections) → **editor review** (polish) → QA repair.
   - `ultra`: everything in high + **ruthless critique/revise** + **back-translation verification & fix** + up to two QA repair rounds. Back-translation renders the Persian back to literal English without the source, then compares it with the original to catch hidden meaning drift.
   Final polished lines (not just drafts) are written to the TM and cache. AI output gets Persian orthography polishing (Arabic ي/ك/ة → Persian ی/ک/ه, tatweel removal, `? ;` → `؟ ؛`, comma → `،`, Persian digits, spacing tidy).
3. **Rendering** — for every bubble:
   - speech / shout: dominant paper colour is estimated; original strokes are detected via a local blurred-background difference, large border blobs (bubble outline/art corners) are ignored, and strokes are filled by iterative diffusion so bubble outlines stay intact.
   - narration / thought / sfx: original lettering is cleaned first, then a rounded translucent dark glass plate is drawn so nothing ghosts through and clean backgrounds stay clean.
   - text is shaped with `cosmic-text` (bidi + Arabic joining + Nastaliq), binary-searched to fit inside the bubble, and centred line-by-line (RTL-aware).
   - colours are selected from the measured background luminance for guaranteed contrast.
   - **tilted bubbles:** if `rotation` is non-zero (±45°), text is rendered on a transparent layer, bilinearly rotated (premultiplied alpha) and blended; glass plates are rotated around the same centre. Vision AI may return `"rotation"` in annotations; sidecar JSON can set it per bubble.
   - **busy artwork:** when text is drawn directly on detailed art (no glass plate) and more than ~22% of sampled pixels differ strongly from the dominant paper colour, a thin contrasting halo is drawn around glyphs.
   - **overflow feedback:** if a line still does not fit at the minimum font size (8 px), the renderer reports its index. With `style.auto_shorten = true` (default) KUMO asks the AI for a shorter phrasing, accepts it only if it is shorter, updates the cache, and re-renders from a freshly loaded original image (up to two passes). If the text still overflows, a note is logged and the smaller font is kept.
   - **digits:** AI output for Persian targets is normalised to Persian digits (۰–۹) before caching/rendering/export (including review, shorten and novel output).
4. **Packaging** — formats come from `[output].formats` or `--formats` (`pdf`, `cbz`, `pages`, `long`; `all` expands to every format). JPEG quality `render.quality`; PDF max page width `render.max_width` (long pages split at 12,000 pt), CBZ with `ComicInfo.xml`; optional end page (`render.end_page`, disabled by `--no-end-page`); `long` merges rendered chapter pages into tall webtoon strip JPEGs (normalised widths, split at 40,000 px, credits page excluded).

## Quality controls

- `style.quality = "fast" | "balanced" | "high" | "ultra"` or `--quality` per run; `style.review = true` forces the editor review pass in any mode.
- `--translate-only` translates and updates `_cache/annotations` + `kumo-report.json` without rendering; inspect/edit translations, then re-run without `--translate-only` to render from cache (no AI translation calls).
- `kumo glossary extract <input> --bible` builds/updates `story-bible.md` alongside `glossary.toml`; both are auto-discovered next to chapters/series. Pass `--bible FILE` to override.
- `qa_remaining` and `quality_mode` are stored in `kumo-report.json` / `novel-report.json` for automated gating.

## Style buckets

| Bucket | Trigger | Font | Colour |
| --- | --- | --- | --- |
| Normal | default speech | Vazirmatn 700 | dark ink / light on dark |
| Shout | ALL-CAPS + `!`, or 2+ `!` | Lalezar | crimson / salmon |
| Profane | insults/profanity words | Lalezar / Vazirmatn 900 | deep red / salmon |
| Thought / narration | `...`, thought/narration kind | Vazirmatn 400 + glass plate | slate / soft white |
| System | `[bracket]` or system keywords | Vazirmatn 700 | blue on light / ice white on dark |
| SFX | `sfx` kind | Lalezar + glass plate | violet |
| Ending | "To Be Continued" | Noto Nastaliq Urdu | slate / white |

## Persian scanlation prompt (summary)

- Read the whole batch first, match scene mood, jokes, taunts, sarcasm and character voice.
- Natural colloquial Persian by default (`tone = "formal"` switches to polished written Persian for the whole series); proper punctuation and ZWNJ; no translationese.
- Profanity translated with matching force, no censorship/exaggeration.
- System/UI text concise and consistent; Persian digits, Latin HP/MP/ranks.
- Bubble-friendly lengths; sfx become short natural Persian sound words (SFX are translated too, not skipped).
- Glossary terms MUST be used exactly as given; recent-page history keeps names/terms/tone consistent.
- Return only a JSON array of strings in the same order.

## Translation memory & glossary

See [GLOSSARY_AND_MEMORY.md](GLOSSARY_AND_MEMORY.md). In short: a `glossary.toml` next to the chapter (or up to 3 parents / output folder) is merged automatically; `kumo glossary extract` builds one with AI from annotations; every AI translation is stored in `~/.kumo/tm.json` and reused across chapters (`kumo tm stats|search|export|clear`).

## Caching rules

- Page cache (`_cache/annotations`) already contains translations → reused as-is unless `--force`.
- Sidecar JSON without `translated` → TM is consulted, then AI.
- `--mock` never calls AI for translation and never writes to the TM (annotation still needs a sidecar/cache or a vision model).
- After auto-shortening, the cache is updated with the shorter text so a resume does not ask again.

## Sidecar JSON

```json
{
  "bubbles": [
    {
      "id": 1,
      "type": "speech",
      "text": "I can't back down now.",
      "bbox": [120, 340, 880, 520],
      "translated": "الان دیگه نمی‌تونم عقب بکشم.",
      "skip": false
    }
  ]
}
```

- `type`: `speech | narration | thought | system | shout | sfx`
- `bbox`: `[x0,y0,x1,y1]` in 0..1000 page coordinates, around the area where translated text should be drawn.
- `rotation`: optional tilt in degrees, positive = clockwise, clamped to ±45 (default 0).
- `translated` optional; leave it out to let KUMO translate.
- Input folders and CBZ/ZIP pages are sorted naturally (`page2` before `page10`); hidden/junk files (`._*`, `.DS_Store`, `__MACOSX`, `Thumbs.db`, `desktop.ini`) are ignored.

## Output formats

| Format | Files | Notes |
| --- | --- | --- |
| `pdf` | `<chapter>-fa.pdf` | Primary high-quality output. JPEG pages, Unicode UTF-16 title, long pages split at 12,000 pt, width capped by `render.max_width`. |
| `cbz` | `<chapter>-fa.cbz` | Stored JPEG pages + `ComicInfo.xml` (title, series, number, language, RTL manga flag, page count, writer). |
| `pages` | `pages/001_<stem>.jpg`, `pages/zzz_kumo_end.jpg` | Rendered page images (also used for dashboard previews). |
| `long` | `<chapter>-fa-long.jpg` or `-long-01.jpg`… | Merged webtoon strip; widths normalised to the widest page; parts split at 40,000 px; end page excluded. |

Default `[output].formats = ["pdf", "cbz", "pages"]`; override per run with `--formats pdf,long`.

## Fonts

Bundled under OFL in `assets/fonts/`:
- **Vazirmatn** (Regular/Bold) — UI/dialogue
- **Lalezar** — display/shouts/sfx
- **Noto Nastaliq Urdu** — Nastaliq accents & ending
