# KUMO Novel — Light Novels & Web Novels

`kumo novel` turns light novels, web novels and other long-form books into clean Persian editions: a print-ready **A4 PDF**, an **EPUB 3** book, **Markdown** and plain **TXT** — using the same glossary and translation memory as manga translation.

## Quick start

```bash
# any of: .epub .txt .md .html .xhtml, or a folder of text files
kumo novel ./book.epub -o ./out/book --formats pdf,epub,md,pages

# with a series glossary and metadata overrides
kumo novel ./book.txt -o ./out/book \
  --glossary ./glossary.toml --title "The Blade of Dawn" --author "A. Writer" \
  --tone formal --formats all

# machine-readable report for agents/scripts
kumo novel ./book.epub --json > report.json
```

Or from the dashboard: **Translate a light novel / web novel** card → pick the input file, choose PDF / EPUB / Markdown / TXT / preview pages, press **Translate novel**; the rendered pages preview inline and every artifact is downloadable.

## Supported inputs

| Input | Notes |
| --- | --- |
| `.epub` | Reads `META-INF/container.xml` → OPF → spine order; parses XHTML chapters (headings become chapter titles), `dc:title` and `dc:creator`. |
| `.txt` | UTF-8 (with/without BOM) and UTF-16 LE/BE with BOM. Detects chapter headings (`Chapter 12`, `Ch. 3: ...`, `Prologue`, `Epilogue`, `Part II`, `Interlude`, `فصل ۱۲`, `بخش`, ...) and scene breaks (`***`, `* * *`, `---`). Hard-wrapped lines are joined into paragraphs on blank lines. |
| `.md` | `#` / `##` headings become chapters (a leading `# Book Title` becomes the book title); emphasis/links/code markers are cleaned for translation; `> blockquotes` supported. |
| `.html` / `.xhtml` | Scripts/styles/head/nav removed; first `h1`–`h3` becomes the chapter title; entities decoded; block tags become paragraphs. |
| Folder | All `.txt`, `.md`, `.html` files sorted naturally become chapters. |

Very long paragraphs are split at sentence boundaries (≈900 characters) so they always fit a printed page; dividers become `❖` ornaments.

## Translation

- **Literary prompt** (`KUMO Novel`): narration in polished, readable Persian; dialogue natural and character-appropriate; idioms, jokes, taunts, inner monologue and battle cries localised without stiff translationese; system/game windows concise with bracket style; Persian digits and ZWNJ. `tone = "formal"` switches dialogue to formal Persian too; `colloquial` (default) keeps literary narration with natural dialogue.
- **Glossary** (`glossary.toml` next to the book, ≤3 parent folders, output folder, or `--glossary`): terms are included verbatim in every prompt and the config extra rules apply.
- **Translation memory**: paragraph lookups use kind `novel`, titles use kind `novel-title`; repeated paragraphs/titles across chapters/books are reused without AI calls. New translations are written back to `~/.kumo/tm.json` (never in `--mock`).
- **Batching**: paragraphs are grouped (~5,200 chars / ≤14 paragraphs) and translated as a JSON array; a failed batch is automatically split in half recursively, so one stubborn batch never fails the whole chapter. Invalid replies trigger corrective retries.
- **Titles**: book + chapter titles are translated together in a single AI request and cached/reused through the TM.
- **Quality modes** (`--quality fast|balanced|high|ultra` or `[style].quality`): balanced adds QA + paragraph repair; high adds a senior-editor review pass; ultra adds critique/revise and a second QA round. Story bible (`story-bible.md`) and next-paragraph look-ahead context are always used when available.
- **Optional review** (`style.review = true`): forces the editor pass in any mode.
- **Resumable cache**: `_cache/novel/ch-0001.json` stores source/translation pairs per chapter; with `--force` they are ignored. Unchanged paragraphs are reused even if the book is edited.
- **Mock mode** (`--mock`): no API calls (known demo phrases are translated, other paragraphs kept); useful for trying layouts offline.

The chapter cache, TM and glossary mean re-running a book after changing a few lines only translates the new/changed paragraphs.

## Outputs

Configure defaults in `config.toml`:

```toml
[novel]
formats = ["pdf", "epub", "md"]   # pdf, epub, md, txt, pages, all
page_width = 1240
page_height = 1754
margin = 110
font_size = 38.0
line_height = 1.9
quality = 90
cover = true
page_numbers = true
author = ""
```

| Format | File | Details |
| --- | --- | --- |
| `pdf` | `<name>-fa.pdf` | A4 PDF (`595pt` wide) built from high-resolution rendered pages. Procedural aura cover (title in Nastaliq, author, KUMO branding) unless `cover = false`; chapter label + heading, accent divider, right-aligned RTL prose, `❖` scene breaks, page numbers, running chapter header, and **clickable PDF bookmarks/outline** for every chapter (Unicode titles, opens the reader TOC). |
| `epub` | `<name>-fa.epub` | EPUB 3: first zip entry `mimetype` stored, `META-INF/container.xml`, OPF metadata (title, author, `dc:language`, modified date, deterministic UUID), `nav.xhtml` + `toc.ncx`, per-chapter XHTML, embedded **Vazirmatn Regular/Bold**, RTL CSS, justified paragraphs, cover image + cover page. |
| `md` | `<name>-fa.md` | Clean Markdown for editing/LLMs: `# title`, `> author`, `## chapter`, paragraphs, `* * *` breaks. |
| `txt` | `<name>-fa.txt` | Plain text, same structure. |
| `pages` | `pages/001.jpg…` | Rendered page previews (also used by the dashboard). |

Output default folder: `<input-stem>-kumo-fa` next to the input. Every run writes `novel-report.json` and appends `~/.kumo/novel-history.jsonl`; `kumo stats` and `/api/stats` include novels.

### Typesetting details

- Pages are rasterised with `cosmic-text` using the bundled Vazirmatn (body) and Lalezar (chapter label) fonts, rendered at 1240×1754 (≈150 DPI A4) and encoded as JPEG at `quality`.
- Paragraphs are measured with the real shaping engine and never clipped: a paragraph that would overflow a page moves whole to the next page; if a single paragraph is taller than the text column it is split at a nearby word boundary. Font size, line height, margins and page size are config values.
- RTL text is right-aligned per line; LTR target languages are left-aligned automatically. Persian page labels/digits are used for `fa`.
- Cover: procedural `aura` background with dark veil, Nastaliq title auto-fitted to the page width, author, divider line and KUMO channel branding.
- EPUB uses the same cover image as `cover-image`; fonts are embedded so Persian reads correctly even on readers without system fonts.

## CLI reference

```
kumo novel <input>
  [-o, --output DIR] [--formats pdf,epub,md,txt,pages]
  [--mock] [--force] [--glossary FILE] [--series NAME]
  [--title TITLE] [--author AUTHOR] [--tone colloquial|formal] [--json]
```

`--formats all` selects every format.

## Notes & limitations

- KUMO Novel translates **text**. Cover images/illustrations inside an input EPUB are not copied to the output; a new procedural cover is generated. HTML/XHTML images are ignored.
- The PDF is a raster typeset book (like a high-resolution scan) to guarantee perfect Persian shaping and ZWNJ without embedding complex shaping instructions; text export (MD/TXT/EPUB) is fully selectable/searchable.
- Very large books are translated chapter by chapter; each chapter is cached, so an interrupted run resumes where it stopped. Use `--max`? not needed — pass a folder or split files if you want partial runs.
- Translation quality depends on the configured model; `style.review = true` adds an editing pass at the cost of extra tokens.
