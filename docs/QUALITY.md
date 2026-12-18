# KUMO Translation Quality Guide (v0.4)

KUMO v0.4 adds a multi-stage **quality engine** on top of the scanlation prompt: story bibles, look-ahead context, fidelity audits, editor review, critique & revise, and a heuristic QA pass with targeted repair. This document explains how each mode works, how to tune it for any genre, and how to measure quality.

## Quality modes

Set globally with `style.quality` in `config.toml`, per run with `--quality fast|balanced|high|ultra`, in the dashboard Settings → Translation → **Translation quality**, or per MCP tool call (`quality` arg).

| Mode | What runs for each batch | Extra AI calls | Best for |
| --- | --- | --- | --- |
| `fast` | Draft translation only (+ bubble overflow auto-shorten when rendering) | 1× | Quick drafts, previewing a new series, cheap bulk passes |
| `balanced` (default) | Draft → **heuristic QA** → targeted repair of flagged lines | 1× + (only if issues) 1 tiny repair call | Everyday chapters: strong prompt + automatic safety net |
| `high` | Draft → **fidelity audit** (meaning corrections) → **senior editor review** (polish) → QA repair | ≈3–4× | Final chapters you care about; dialogue-heavy or joke-heavy scenes |
| `ultra` | Draft → fidelity audit → editor review → **ruthless critique/revise** → **back-translation verification** (round-trip meaning check) → QA repair (up to 2 rounds) | ≈6–7× | Flagship chapters, complex arcs, scanlation-grade releases, quality benchmarks |

Notes:
- `balanced` is the default so existing workflows get automatic QA repairs at almost no extra cost (repair only sends flagged lines, often none).
- `style.review = true` still forces the editor review pass in any mode (legacy behaviour).
- Failed batches are split in half recursively in all modes, and malformed replies (including Persian-guillemet pseudo-JSON such as `[«...»]`) are tolerated or retried with the model shown its error.
- The report (`kumo-report.json` / `novel-report.json`) records `quality_mode` and `qa_remaining` so automation can gate on unresolved issues.

## Story bible — `story-bible.md`

A compact series bible keeps names, voices, jokes and continuity consistent across chapters — the thing that makes scanlations feel human-edited.

KUMO auto-discovers `story-bible.md` (or `kumo-bible.md`) exactly like `glossary.toml`: explicit `--bible FILE`, then the chapter folder and up to 3 parents, then the output folder. Place it in the **series root** and every chapter inherits it.

Generate or update one from a chapter's annotations:

```bash
# build/expand glossary.toml AND story-bible.md together
kumo glossary extract ./solo-leveling/chapter-135 --bible
# or point to an output folder that has _cache/annotations
kumo glossary extract ./out/chapter-135 --bible
```

The model reads the chapter's source lines, existing glossary and any existing bible, then writes/updates:

```markdown
# Story Bible — Solo Leveling

## Premise & Setting
(genre, current arc, tone)

## Tone & Comedy
(register rules; how narration, banter, jokes, insults and dramatic beats should read)

## Characters & Voices
- **Sung Jinwoo (سونگ جین‌وو)** — calm, terse... short declaratives; orders («برخیز»); deadpan humour...
- **Jin-Ho (جین‌هو)** — anxious, awed comic relief; calls Jinwoo «هیونگ‌نیم»...

## Recurring Jokes & Catchphrases
## Continuity & Terminology Notes
```

Tips:
- Edit it freely; it is plain Markdown and is injected verbatim into every translation prompt (truncated at 12 000 characters).
- Keep **speech voices** specific (register, verbal tics, how they address others) and list ongoing plot facts (deaths, counts, plans) — KUMO also uses it during fidelity/critique passes.
- Prefer natural spoken Persian forms for recurring addresses (e.g. «پادشاهم»، «هیونگ‌نیم») rather than literal ones.
- Existing facts are preserved when re-running `glossary extract --bible`; review the diff before committing.

## How each pass works

### 1. Draft prompt (all modes)
- **Fidelity first** rule: never add/drop details, preserve numbers and singular/plural, keep exact nuance.
- **Register per speaker/scene**: casual dialogue must use spoken contractions (می‌کنن، شدن، می‌آن، سایه‌هات، پادشاهم); formal characters, officials, royals, strangers and narration stay written/polished.
- Jokes, puns, roasts, sarcasm and insults adapted for equal effect; profanity matched in force.
- System/UI windows concise with consistent bracketed terms, Persian digits, Latin HP/MP/ranks.
- Scanlation shorthand: `QC/N`, `TL/N`, `TN` → «یادداشت:»؛ `NOVEL CH.172-174` → «فصل ۱۷۲-۱۷۴ رمان»؛ `S-Ranks` → «شکارچی‌های رتبه S».
- Story bible + glossary + extra rules + page look-ahead + rolling history of the last 24 lines.
- Style examples anchor colloquial rhythm, contractions, idioms and system text.
- Persian orthography polish is applied to every AI output: Arabic ي/ك/ة → Persian ی/ک/ه, tatweel removed, `? ;` → `؟ ؛`, comma → `،` between Persian words, Persian digits, tidy spacing (ZWNJ kept).

### 2. Fidelity audit (high / ultra)
A bilingual meaning audit compares source and translation and returns corrections **only for lines with concrete meaning problems**: mistranslation, added actions, dropped details, wrong singular/plural, wrong numbers/names, reversed logic, lost joke point. Temperature is low (0.2) to favour precision.

### 3. Senior editor review (high / ultra / `style.review`)
A Persian line-editor polish pass with an explicit **fidelity guard** (leave faithful lines unchanged; never change meaning) that focuses on stiff/bookish dialogue, natural contractions, rhythm, humour and bubble-friendly length.

### 4. Ruthless critique & revise (ultra)
A final audit asks for revisions **only** where meaning drifted, register is off, humour was lost, Persian is unnatural, or glossary/story-bible consistency broke; already-excellent lines are left untouched.

### 4b. Back-translation verification (ultra)
The current Persian lines are translated back into literal English **without showing the source**, then compared against the original English (low temperature). Any line where the round-trip meaning drifted — added/omitted detail, wrong subject/tense/negation, numbers, singular/plural, altered joke/nuance — is returned as a corrected Persian line that keeps the established style, register, glossary and story-bible voices. This catches hidden meaning errors that a direct review can rationalise away.

### 5. Heuristic QA + targeted repair (balanced / high / ultra)
Rust-side checks (no AI cost) on every translated bubble/paragraph:

| Issue | Detection | Repair instruction |
| --- | --- | --- |
| `untranslated` | translation identical to source, or zero Persian letters when source has letters | translate fully into natural Persian |
| `glossary_missing` | a glossary source term appears in the line but its required Persian rendering is absent (ZWNJ/space variants accepted) | use the glossary term exactly (while keeping the idiom natural) |
| `numbers_missing` | numeric tokens from the source are absent in the translation (Persian digits accepted) | restore the numbers with Persian digits |
| `too_long` / `too_short` | translation > 2.8× or < 0.32× the source length (non-SFX, useful length) | tighten without losing meaning / restore dropped content |
| `retained_english` | ≥3 source English words (or any with <6 Persian letters) remain untranslated, excluding HP/MP/EXP, ranks and glossary terms | translate/transliterate into Persian |
| `duplicate` | two different source lines received the same non-trivial translation (bubbles only) | write a distinct translation |

Flagged lines are sent with their exact problem list to a low-temperature QA Fixer; `ultra` allows two repair rounds. Remaining issues are logged, added to the page/chapter QA count and stored in `qa_remaining` of the report.

## Tuning by genre / content type

- **Action / shounen / hunter-system**: add system/rank terms to the glossary (`System`, `Quest`, `Dungeon`, `Rank`, `Monster`…); put the system message style in `extra_rules`; KUMO keeps السّیستم/اعلان consistent automatically via QA.
- **Comedy / gag manga**: use `--quality high` or `ultra`; add recurring gags and character speech tics to the story bible; put "localize jokes by effect, never explain them" in extra rules (already in the base prompt).
- **Romance / drama / slice-of-life**: make sure the story bible lists how each character addresses the other (تو vs شما، هیونگ/اونی/آقای...) and their formality drift over the story; default colloquial tone fits dialogue, narration stays polished.
- **Isekai / fantasy / light novels**: put world terms, ranks, magic system rules and honorifics in the glossary + bible; for `kumo novel` prefer `--quality high` (review) or `ultra` (review + critique + 2 QA rounds).
- **Mature / profanity**: KUMO matches force without censorship; add preferred slang/setting in extra rules (e.g. street tone, historical tone) to steer vocabulary.
- **Colored webtoons / long strips**: same pipeline; export with `--formats pdf,long`; rotation + halo + glass plates handle tilted SFX and busy colored art.
- **Bulk backlog**: `--quality balanced` (default) is near-free; upgrade favorite chapters to `high`/`ultra` later. Since the cache stores the final polished text, re-running `--force --quality ultra` on a chapter regenerates translations with higher passes; or use `--translate-only` to review text before rendering.
- **Human-in-the-loop**: polish lines in the dashboard **Translation editor & learning** card (or edit cache JSON), press Save — KUMO updates the cache and teaches the TM (`kumo learn <path>` does the same from CLI/MCP). Run `kumo qa <path> --strict` (or MCP `kumo_qa`) to gate releases on unresolved issues.

## Recommended production workflow

```bash
# 1) annotate one or two chapters cheaply
kumo translate ./series/ch-01 -o ./series-out/ch-01 --annotations-only
# 2) build/extend glossary + story bible from the annotations
kumo glossary extract ./series/ch-01 -o ./series/glossary.toml --bible
# 3) review glossary.toml and story-bible.md (5 minutes well spent)
# 4) translate the chapter with QA/editor passes; translate-only lets you inspect text first
kumo translate ./series/ch-01 -o ./series-out/ch-01 --quality ultra --translate-only
# 5) render from the cached (polished) translations — no AI translation calls
kumo translate ./series/ch-01 -o ./series-out/ch-01 --formats pdf,cbz,pages,long
# 6) batch the rest of the series with the shared glossary/bible/TM
kumo series ./series -o ./series-out --skip-existing
```

Agents can do the same via MCP (`kumo_annotate` → `kumo_glossary_extract` → `kumo_translate` with `quality`).

## Measuring quality

- Real-A/B benchmarking method and results against the legacy KURU pipeline on the latest translated chapter (Solo Leveling ch135): see [QUALITY_EVAL_CH135.md](QUALITY_EVAL_CH135.md).
- Every run reports `qa_remaining`, per-stage seconds and translation memory hits; use them as regression signals.
- **Chapter 130 production evaluation (KUMO v0.5.2 vs legacy KURU pipeline)**: blind A/B judge on 65 differing lines → KUMO **42**, legacy **16**, tie 7; after an 18-line editor pass in KUMO's dashboard editor, 51 differing lines → KUMO **37**, legacy **6**, tie 8. Rendering: 27 s locally vs 193 s legacy browser render, with ghost-free bubbles and a readable system panel. Full report: [QUALITY_EVAL_CH130.md](QUALITY_EVAL_CH130.md).
- **Renderer reliability (v0.6.0)**: lettering removal is two-phase and glyph-shaped — the cleaner segments each bubble's own paper region on the untouched page, protects outlines/artwork/neighbouring bubbles, estimates local paper colour and erases glyphs (+ anti-aliasing/glow) with pyramid harmonic inpainting using only that bubble's paper colours. No rectangular fill patches, no colour bleed, no ghost text; dark glowing bubbles, tinted light bubbles and gradient system panels all render cleanly. Long PDF pages split into balanced sheets.
- Automated tests cover QA heuristics (untranslated, glossary, numbers, duplicates), annotation sanitizing, glyph precision cleaning of tinted/outlined bubbles, PDF bookmarks, PDF balanced splitting, learning from caches, Persian orthography, JSON robustness and parsing (see `src/qa.rs`, `src/learn.rs`, `src/model.rs`, `src/pdf.rs`, `src/translate.rs`, `src/glossary.rs`).
