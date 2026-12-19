# Quality evaluation — Solo Leveling ch. 130 (KUMO v0.5.2 vs legacy KURU pipeline)

**Question:** should chapter 130 (the next unpublished chapter) ship with KUMO Studio's Linux binary instead of the legacy KURU pipeline, and should the automation switch to KUMO?

**Answer:** yes. On the same chapter, same model (`deepseek/deepseek-v4.1-flash-1214-free`) and same OCR data:

- **Blind A/B judge, KUMO ultra first pass vs legacy pipeline (65 differing lines):** KUMO **42**, legacy **16**, tie **7**.
- **After the human/editor pass in KUMO's Translation Editor & Learning (51 remaining differing lines):** KUMO **37**, legacy **6**, tie **8** (KUMO wins 86% of decisive lines).
- **Rendering:** KUMO's own renderer with the v0.5.2 cleaning/panel fixes renders clean bubbles (no ghost text), a readable multi-paragraph system window and a properly wrapped Persian PDF — with **no browser, no login, no KURU render service**. The full 30-page chapter renders locally in **27 s** (15.6 s typography + packaging) vs **193 s** for the legacy Chromium/KURU layout render.

## Subject & fairness setup

- **Chapter:** Solo Leveling ch. 130 — first unpublished chapter (ch. 129 was the last legacy release). The legacy `fast_runner` had been stuck in a retry loop on ch. 130 because one OCR item had an empty source line (`""`); `translate_chapter.py` rejected the empty string in its JSON array forever.
- **Same sources:** both pipelines use the exact KURU OCR output (`mytrans/ch130/responses.json`, 178 raw items across 30 pages).
  - Legacy baseline: the unmodified legacy prompt (`translate_chapter.py`, same model, 133 non-empty unique lines, whole-chapter one-shot; **133/133 translated**), rendered with the legacy `render_kumo.py` KURU layout engine (17.4 MB PDF, 31 pages).
  - KUMO: `kumo_prepare.py` merged overlapping pieces, dropped scanlation credits/SFX/empty/Korean junk and kept **91 story/system bubbles** (30 pages, sidecar JSON 0..1000). `bin/kumo` v0.5.2 ran `translate --quality ultra --translate-only` with a curated 80-term series glossary (`series/solo-leveling/glossary.toml`) and a chapter-130 story bible; 590 s, **91/91 translated**, 0 TM hits at start, QA left 1 (stat-only `[MP : 109,433]` false positive, fixed in v0.5.1).
  - Human/editor pass: 18 lines edited through the dashboard `/api/editor/save` (equivalently the **Translation editor & learning** card), which atomically updated the caches and taught the translation memory (89 entries). Edits fixed real issues identified by review and blind judge: tag question «مگه نه؟», truncated line «با زور--!!», stronger insult «حرومزاده», «واکنش نشون بده» for *respond*, «نزول خواهد کرد» for *descend*, cleaned OCR tilde in the system window, removed added brackets on `REWARD / STATUS RECOVERY`, orthography «جرأت», etc.
- **Judge:** blind, randomized A/B order, temperature 0, line-by-line identical criteria for fidelity, natural colloquial Persian, voice/register, bubble-friendly concision and system formatting; name/equivalent choices explicitly neutral. All aligned pairs were judged (no cherry-picking).

## Results

### Blind judge

| Stage | Compared lines | KUMO wins | Legacy wins | Ties |
| --- | --- | --- | --- | --- |
| KUMO ultra (AI only, before edit) | 65 differing of 91 | **42** | 16 | 7 |
| KUMO ultra + editor pass (final ch. 130) | 51 differing of 91 | **37** | 6 | 8 |

- Identical/near-identical lines after normalization: 26 before edits, 40 after edits.
- By type (final): speech 34–6–6; system 3–0–2.
- The legacy wins after edits are mostly stylistic preferences or OCR/source artifacts; none is a meaning error in KUMO.

### Rendering comparison (KUMO v0.5.2 vs legacy KURU layout)

Checked 30 pages side by side (PDFs rendered at 900 px page width):

| Aspect | Legacy KURU layout pipeline | KUMO v0.5.2 |
| --- | --- | --- |
| Runtime | Chromium + readkuru.com login + intercepted `/api/pctr` / page requests + downloaded KURU PDF + end page: **193 s** | local Rust render + PDF: **27 s** (15.6 s typography); no browser/login/network |
| Cleaning | OpenCV stroke mask + Telea inpaint (good, but relies on Python/OpenCV) | Rust dominant-colour mask + 5 px dilation + row/column interpolation (flat fill for dense masks); no ghost lettering/glow, no flat black blobs on gradient panels |
| Bubble typography | KURU pagetr.js auto-fit, categories/fonts | KUMO font fitting (Vazirmatn/Lalezar/Nastaliq); 91 bubbles, **min font 22.3 px**, 0 overflow/shortened |
| System panels | Good system style; kept some scanlation title/credit bubbles in English/translated form | Clean multi-paragraph system window with readable light text on dark panel (18-line fit); credits/SFX skipped so original art is untouched |
| Output size | 17.4 MB, 31 pages, 675 pt wide pages | **24.9 MB**, 31 pages (30 + KUMO × Escanor end page), 540 pt page width |

Two real KUMO renderer bugs were discovered by this benchmark and fixed in **v0.5.2** (after v0.5.0/v0.5.1):
1. Thick/glowing lettering survived as ghost text because the mask used only the local blurred difference; tight boxes also dropped border-touching glyph components as "artwork".
2. Big system windows were limited to 6 lines, forcing 8 px unreadable text; raised to 18 lines.

## What KUMO's ultra pass did on ch. 130

- Draft + fidelity audit + senior editor review + ruthless critique + back-translation verification + 2 QA repair rounds; per-page checkpoints over 30 pages, 590 s.
- Heuristic QA after edits: **0 issues** with the v0.5.2 binary (`kumo qa ./out --glossary ... --json`), including numbers, glossary, retained English, duplicates, ZWNJ-tolerant terms.
- TM/learning: editor save wrote the 18 edits into the persistent TM so future chapters reuse them without AI calls.

## Reproduce

Fixture kept in `/tmp` (no copyrighted manga text is committed): KURU OCR pieces in `kumo/mytrans/ch130/responses.json`, KUMO prep in `kumo_prepare.py`, judge in `/tmp/kumo-ch130-eval/judge_ch130.py`, results in `judge_results_pre_edit.json` and `judge_results.json`.

```bash
python3 kumo_prepare.py 130                       # pages + sidecars (30 pages, 91 bubbles)
KUMO_HOME=data/kumo-home ./bin/kumo translate mytrans/ch130/kumo/chapter-130 -o mytrans/ch130/kumo/out \
  --quality ultra --formats pdf --translate-only \
  --glossary series/solo-leveling/glossary.toml --bible series/solo-leveling/story-bible-ch130.md \
  --series "Solo Leveling"
./bin/kumo qa mytrans/ch130/kumo/out --glossary series/solo-leveling/glossary.toml --json
```

## Decision

KUMO v0.5.2 is **better than the legacy KURU pipeline on both text and rendering reliability**, so chapter 130 and all following chapters are produced by `kumo_runner.py` (KUMO Linux binary + the same Telegram database channel / D1 / index / GitHub archive publisher). The legacy fast_runner service is stopped.

## v0.6.0 re-render note

After the ch. 130–133 production run, user review spotted rectangular cleanup patches / background bleed on a few bubble styles (tinted white bubbles, glowing dark bubbles, outlined white-on-gradient captions, overlapping boxes). The cleaner was rebuilt in **v0.6.x** (two-phase rendering + glyph-shaped paper-aware masking + pyramid harmonic inpainting + shadow/coloured-glow cleanup on light bubbles + balanced PDF splitting). Chapters 130–133 were re-rendered from their cached translations and **replaced in the database channel/D1/archive** with **KUMO v0.6.2** (new Telegram messages 149–152). Translation scores above are unchanged; rendering now preserves bubble gradients and outlines without ghost text, drop-shadow ghosts, rectangular patches or background bleed.
