# Glossaries, Translation Memory & History

KUMO keeps long series consistent and gets faster/cheaper as it learns from your chapters.

## 1. Per-series glossary — `glossary.toml`

Put a `glossary.toml` file next to a chapter (or in the series root / output folder). KUMO searches:

1. `--glossary <path>` if given,
2. the chapter folder and up to 3 parent folders (`glossary.toml`),
3. the output folder.

```toml
series = "Solo Leveling"
extra_rules = [
  "Jin-Woo speaks informally with close allies but formally to guild masters.",
  "System windows use bracket tags like [اعلان سیستم].",
]

[terms]
"Sung Jin-Woo" = "سونگ جین وو"
"Shadow Monarch" = "پادشاه سایه"
"Guild" = "گیلد"
```

- `[terms]` are injected into every translation prompt as mandatory source ⇒ target mappings. File terms override terms with the same key from `config.toml [style.glossary]`.
- `extra_rules` are appended to `style.extra_rules` (deduplicated).
- The glossary is merged at runtime; your `config.toml` is not modified.

### Managing glossaries

```bash
# work on ./glossary.toml (or pass --file path)
kumo glossary add "Sung Jin-Woo" "سونگ جین وو"
kumo glossary rule "Use informal tone between close friends."
kumo glossary list
kumo glossary remove "Sung Jin-Woo"

# AI-assisted: build/expand a glossary from an annotated chapter
kumo translate ./chapter-12 --annotations-only     # produces _cache/annotations (needs vision model OR sidecar JSON)
kumo glossary extract ./chapter-12                 # writes ./chapter-12/glossary.toml
kumo glossary extract ./chapter-12 --out ./glossary.toml --force
```

`extract` reads source text from the annotation cache and any sidecar JSON files, then asks the configured chat model for character names, places, organizations, skills, items and short style rules. Existing entries are kept unless `--force` is used. The generated file is a normal `glossary.toml` — review and edit it by hand.

The dashboard's **Global glossary** card edits `[style.glossary]` in `config.toml` directly.

## 2. Translation memory — `~/.kumo/tm.json`

Every successful AI translation is stored keyed by *(normalised source text, bubble kind, target language)* with its translation, series name and reuse count.

- **Exact lookup** normalises case, whitespace, curly quotes and dashes.
- **Fuzzy lookup** reuses near-identical lines (≥ 12 characters, at most ~7% edit distance, same kind/target) — handy for repeated SFX or stock lines. Fuzzy lines are not counted as exact reuses.
- Cache priority on a page is unchanged: `<output>/_cache/annotations/*.json` (which already contains translations) → sidecar JSON → vision AI. TM is only consulted for bubbles that still lack a translation, so cached chapters never touch it.
- Only non-mock translations are recorded. Mock mode does not write to the TM.
- The TM is saved atomically after every page; a crash loses at most the current page.

```bash
kumo tm stats                     # entries, total uses, series count, file path
kumo tm search "guard"            # search source or translation
kumo tm export ./tm.tsv           # TSV for spreadsheets / CAT tools
kumo tm clear --yes               # wipe the memory
```

Location: `$KUMO_HOME/tm.json` (default `~/.kumo/tm.json`). Delete the file any time to reset. Entries are bounded (60 000) with least-used eviction.

## 3. History & reports

Each completed chapter writes `<output>/kumo-report.json` and appends a line to `~/.kumo/history.jsonl`:

```json
{
  "timestamp": "2026-12-17 22:53:22",
  "chapter": "chapter-02",
  "series": "Fixture Series",
  "target_language": "fa",
  "pages": 1,
  "bubbles": 4,
  "translated": 1,
  "tm_hits": 3,
  "shortened": 0,
  "min_font": 34.6,
  "duration_secs": 8.1,
  "glossary": "/path/to/glossary.toml",
  "pdf": "/path/to/chapter-02-fa.pdf",
  "cbz": "/path/to/chapter-02-fa.cbz"
}
```

- `translated` counts AI translations; `tm_hits` counts bubbles reused from memory; `shortened` counts auto-shortened bubbles; `formats`, `long_images` and per-stage timings (`annotate_secs`, `translate_secs`, `render_secs`, `package_secs`) are included for optimization.
- **Novels** reuse the same TM with kind `novel` (paragraphs) and `novel-title` (book/chapter titles); novel runs are saved to `~/.kumo/novel-history.jsonl` and aggregated in `kumo stats` / MCP `kumo_stats` under `novel`.
- `kumo stats [--json]` aggregates the history (runs, chapters, series, pages, bubbles, AI translations, TM reuses, shortened lines, total time).
- The dashboard stats strip uses the same data.

## 4. Recommended series workflow

```bash
# once per series
kumo glossary extract ./my-series/chapter-01 --out ./my-series/glossary.toml
# edit ./my-series/glossary.toml (add names you care about)

# translate all chapters, reusing TM + glossary
kumo series ./my-series --output ./my-series-fa --skip-existing
```

- If a chapter is re-run with `--force`, cached annotations are ignored and the page is re-annotated; if a sidecar file provides text, translation happens again (TM may still supply known lines).
- Use `--series "Series Name"` on a single `kumo translate` to label TM entries / reports when no `glossary.toml` exists.
