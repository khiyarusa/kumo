# KUMO Translation & Typography Guide

## Pipeline

1. **Annotations** — each page is either loaded from `<output>/_cache/annotations` (unless `--force`), from a `<stem>.json` sidecar, or annotated by the configured `vision_model`. Tall webtoon pages are sliced into overlapping bands (`~1.9× width`), analyzed separately (with up to two corrective retries if the reply is not valid `{"bubbles":[...]}` JSON), shifted back to full-page normalized 0..1000 coordinates, then deduplicated by text+overlap+centroid distance. `--annotations-only` stops after writing the cache.
2. **Translation** — bubbles on a page without a translation are first looked up in the **translation memory** (exact normalised match, then a conservative fuzzy match for ≥ 12-char lines of the same kind/target). The rest are translated in batches of up to 60. The prompt encodes the KUMO style guide (below), the series glossary (`glossary.toml` merged with config), optional `extra_rules`, tone (`colloquial`/`formal`) and a short history of recent lines from earlier pages. Invalid replies (wrong count/shape) trigger corrective retries where the model is shown its reply and the exact problem. New translations are recorded in the TM and history; `review = true` enables a second polishing pass.
3. **Rendering** — for every bubble:
   - speech / shout: dominant paper colour is estimated; original strokes are detected via a local blurred-background difference, large border blobs (bubble outline/art corners) are ignored, and strokes are filled by iterative diffusion so bubble outlines stay intact.
   - narration / thought / sfx: original lettering is cleaned first, then a rounded translucent dark glass plate is drawn so nothing ghosts through and clean backgrounds stay clean.
   - text is shaped with `cosmic-text` (bidi + Arabic joining + Nastaliq), binary-searched to fit inside the bubble, and centred line-by-line (RTL-aware).
   - colours are selected from the measured background luminance for guaranteed contrast.
   - **overflow feedback:** if a line still does not fit at the minimum font size (8 px), the renderer reports its index. With `style.auto_shorten = true` (default) KUMO asks the AI for a ~30% shorter phrasing, accepts it only if it is shorter, updates the cache, and re-renders that page once from the untouched original image. If the shortened text still overflows, a note is logged and the smaller font is kept.
4. **Packaging** — JPEG quality `render.quality`, PDF max page width `render.max_width` (long strips split at 12,000 pt), CBZ with `ComicInfo.xml`, optional end page (`render.end_page`, disabled by `--no-end-page`).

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
- `translated` optional; leave it out to let KUMO translate.

## Fonts

Bundled under OFL in `assets/fonts/`:
- **Vazirmatn** (Regular/Bold) — UI/dialogue
- **Lalezar** — display/shouts/sfx
- **Noto Nastaliq Urdu** — Nastaliq accents & ending
