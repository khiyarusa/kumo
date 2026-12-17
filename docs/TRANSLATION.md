# KUMO Translation & Typography Guide

## Pipeline

1. **Annotations** — each page is either loaded from `<stem>.json` sidecar or annotated by the configured `vision_model`. Tall webtoon pages are sliced into overlapping bands (`~1.9× width`), analyzed separately, shifted back to full-page normalized 0..1000 coordinates, then deduplicated by text+overlap.
2. **Translation** — bubbles are translated in batches of up to 60. The prompt encodes the KUMO style guide (below), the series glossary from config, and optional `extra_rules`. `review = true` enables a second polishing pass.
3. **Rendering** — for every bubble:
   - speech / shout: dominant paper colour is estimated; original strokes are detected via a local blurred-background difference, large border blobs (bubble outline/art corners) are ignored, and strokes are filled by iterative diffusion so bubble outlines stay intact.
   - narration / thought / sfx: a rounded translucent dark glass plate is drawn instead, hiding the original art lettering cleanly.
   - text is shaped with `cosmic-text` (bidi + Arabic joining + Nastaliq), binary-searched to fit inside the bubble, and centred line-by-line (RTL-aware).
   - colours are selected from the measured background luminance for guaranteed contrast.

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
- Natural colloquial Persian with proper punctuation and ZWNJ; no translationese.
- Profanity translated with matching force, no censorship/exaggeration.
- System/UI text concise and consistent; Persian digits, Latin HP/MP/ranks.
- Bubble-friendly lengths; sfx become short natural Persian sound words.
- Return only a JSON array of strings in the same order.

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
