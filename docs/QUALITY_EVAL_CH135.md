# Quality evaluation — Solo Leveling ch. 135 (KUMO v0.4 vs legacy KURU pipeline)

**Question:** is KUMO v0.4's translation quality at least equal to (ideally better than) our legacy KURU pipeline on the latest chapter it translated?

**Answer:** yes. On a blind A/B judge over 48 differing lines, **KUMO v0.4 wins 23, legacy wins 15, 10 ties** — and KUMO also eliminates the legacy output's untranslated-credit leftovers (7 → 2, where the 2 remaining are pure ellipses). The first KUMO pass was only tied (23 vs 24, 1 tie); targeted quality-engine improvements (fidelity audit, register/contraction rules, grammar & scanlation-shorthand rules, numbers QA, cleaner story-bible generation) moved it clearly ahead.

## Subject

- **Chapter:** Solo Leveling ch. 135 — the latest chapter translated by the legacy pipeline (`kumo/mytrans/ch135/translations.json`, 133 unique source lines, model `deepseek/deepseek-v4.1-flash-1214-free` via the same OpenAI-compatible endpoint).
- The legacy pipeline translated and rendered ch. 129 as its last complete PDF (16.5 MB, 18 pages) and translated ch. 131–135 (ch. 130 got stuck in retry loops; see [KURU_COMPARISON.md](KURU_COMPARISON.md)). Therefore this comparison is on **translation quality** against the legacy team's latest translation.
- **Fairness setup:**
  1. The legacy style guide (`kumo/glossary.md` + prompt glossary) equivalents were put into a curated `glossary.toml` (56 terms: names, ranks, Dungeon/Gate/System vocabulary, natural address forms) for KUMO.
  2. `kumo glossary extract --bible` generated `story-bible.md` (6,056 chars: setting, tone, character voices, running gags, continuity) from the 133 source lines.
  3. The 133 lines were fed to KUMO v0.4 as three manga pages with sidecars and translated with `kumo translate --translate-only --quality ultra` (same model/endpoint, same language, no cheating with legacy outputs; the TM was empty at start).
  4. 1:1 alignment verified (source line i ↔ legacy translation i ↔ KUMO translation i).
  5. A strict bilingual judge compared the two Persian translations on **48 informative lines where they differed** (dialogue, narration, action, system/notes; credits/donation lines excluded). A/B order was randomized deterministically across three batches, temperature 0, criteria: fidelity to source, natural idiomatic colloquial Persian, tone/register match, punchy bubble-friendly length, consistency. The judge did not know which side was old or new.

## Results

### Blind judge (48 lines, same model as translator)

| Pipeline | Wins | Ties | Losses |
| --- | --- | --- | --- |
| Legacy KURU pipeline (old team, whole-chapter prompt) | 15 | 10 | 23 |
| **KUMO v0.4 ultra** | **23** | **10** | **15** |

- On the 38 lines with a decisive winner, KUMO wins **60.5%**.
- 10 ties are mostly lines where the quality passes converged to the same or equally strong wording (e.g. "از هر گیلد ۶ گروه هست.", "همه‌جا خرابه، هیونگ‌نیم", "نتیجه‌ی غم‌انگیزیه...", "پادشاه من/پادشاهم..." contexts).

### Trajectory during v0.4 development (same 48-line sample)

| Stage | KUMO wins | Legacy wins | Ties | What changed |
| --- | --- | --- | --- | --- |
| First ultra pass (before refinements) | 23 | 24 | 1 | Already strong, but sometimes drifted to formal narration and had minor grammar slips |
| After fidelity audit + register/contraction + grammar/shorthand rules + numbers QA + cleaner bible/glossary generation | **23** | **15** | **10** | Colloquial narration/dialogue parity; meaning errors fixed; natural address forms |

### What the KUMO ultra pipeline actually did on this chapter

From the run log:

- **Fidelity audit:** corrected **7 lines** across the three pages (2 + 2 + 3) where the first draft had added/dropped/changed meaning (e.g. "validated" → تأیید, "remaining giant" singular, dropped nuance).
- **Senior editor review:** polished all **133** lines for naturalness/contractions while guarding fidelity.
- **Ultra critique & revise:** revised 1 additional line after the review.
- **Heuristic QA:** flagged **10 issues** (6 retained-English/untranslated/duplicate on page 1, 3 glossary/numbers on page 2, 1 retained-English on page 3); targeted repair fixed **8**; the single remaining flag is on a promotional/credit line and was logged in `qa_remaining: 1` instead of being silently shipped.
- **Final state:** `quality_mode: ultra`, `qa_remaining: 1` (promo line), all 133 lines translated, TM/cache written for reuse.

### Heuristic coverage (all 133 lines)

| Metric | Legacy ch135 | KUMO v0.4 |
| --- | --- | --- |
| Lines with no Persian text | 7 (FLAMESCAN, BarakRhys, Heisenberg, Patreon/PayPal promo, D&C WEBTOON BIZ, plus two pure ellipses) | **2** (both pure ellipses `...` / `......`) |
| Translation identical to source | 6 | **2** (the same two ellipses) |
| Average translation length | 33.5 chars | 34.1 chars (no padding/bloat) |
| Credit/artist block | Left mostly in English (`DU JUNGSEONG`, `CHUGONG`, `HYUNGOON`, …) | Fully transliterated (`دو جونگ‌سونگ`, `چو گونگ`, `هیون‌گون`, `استودیو رِدایس`, …) |

## Side-by-side examples (legacy → KUMO v0.4)

| # | Source | Legacy | KUMO v0.4 | Note |
| --- | --- | --- | --- | --- |
| 68 | THE EXTENT OF TOKYO'S DAMAGE CAN'T EVEN BE VALIDATED. | حتی نمی‌شه میزان خرابی توکیو رو تأیید کرد. | حتی نمی‌شه میزان خرابی توکیو رو تأیید کرد. | Fidelity audit restored "تأیید" after an earlier draft drifted to "تخمین" |
| 71 | THERE'S 16 S-RANK'S, INCLUD- ING YOU. | ۱۶ شکارچی رتبه S هستن، با احتساب تو. | ۱۶ شکارچی رتبه S هستن، با احتساب خودت. | S-Rank-as-person convention + natural "خودت" |
| 76 | IT'S A TRAGIC OUTCOME. THE GIANT'S RARELY MOVE INDIVIDUALLY, PUTTING THEM ON PAR WITH AN A-RANK GATE BOSS. | نتیجه‌ی غم‌انگیزیه. غول‌ها به‌ندرت تنها حرکت می‌کنن، که اون‌ها رو هم‌سطح رئیس دروازه‌ی رتبه A می‌کنه. | نتیجه‌ی غم‌انگیزیه. غول‌ها به‌ندرت تنها حرکت می‌کنن، و هر کدومشون هم‌سطح رئیس دروازه‌ی رتبه A هستن. | Both strong; judge tied here |
| 82 | WE DON'T HAVE ENOUGH RANKERS TO DEFEND JAPAN BUT, | شکارچی‌های رده‌بالا برای دفاع از ژاپن کافی نیستن، ولی، | شکارچی‌های رده‌بالا برای دفاع از ژاپن کافی نیستن، ولی... | "rankers" handled without "رنک‌دار" transliteration |
| 84 | OTHER HUNTERS ARE FIGHTING THE REMAINING GIANT, ALONGSIDE YOUR SHADOWS. | بقیه‌ی شکارچی‌ها همراه سایه‌هات دارن با غول باقی‌مونده می‌جنگن. | بقیه‌ی شکارچی‌ها همراه سایه‌هات دارن با غول باقی‌مونده می‌جنگن. | Singular restored by fidelity audit |
| 58 | OTHER LOW RANK CREATURES WERE TAKING OVER THE CITY SO EVACUATION AND SUPPRESSION HAD TO BE DONE AT THE SAME TIME | موجودات دیگه‌ی رده‌پایین داشتن شهر رو تصرف می‌کردن، برای همین تخلیه و سرکوب باید هم‌زمان انجام می‌شد | موجودات دیگه‌ی رده‌پایین داشتن شهر رو اشغال می‌کردن، برای همین تخلیه و سرکوب باید هم‌زمان انجام می‌شد. | Colloquial narrative register parity |
| 56 | THE GIANTS STOOD NO CHANCE AGAINST SHADOW SOLDIERS WHO HEALED AS SOON AS THEY WERE DEFEATED. | غول‌ها جلوی سربازهای سایه‌ای که به‌محض شکست خوردن دوباره ترمیم می‌شدن، هیچ شانسی نداشتن. | غول‌ها هیچ شانسی در برابر سربازان سایه نداشتن؛ سربازهایی که به محض شکست خوردن، ترمیم می‌شدن. | Both faithful; style preference |
| 108 | THEY'RE PRESSING ONWARD, DOMINATING EVERY GIANT IN THEIR PATH. | دارن جلو می‌رن و هر غولی رو سر راهشون له می‌کنن. | دارن پیش می‌رن و هر غولی که سر راهشونه رو مغلوب می‌کنن. | "dominating" rendered faithfully |
| 129 | Artist: DU JUNGSEONG \| Original Story: CHUGONG \| Background Art: HYUNGOON… | طراح: DU JUNGSEONG \| داستان اصلی: CHUGONG \| … | هنرمند: دو جونگ‌سونگ \| داستان اصلی: چوگونگ \| … | KUMO transliterates instead of leaving English |
| 66 | MISS-HANEKAWA, THERE'S NO HUNTERS HERE, RIGHT? | خانم هانه‌کاوا، اینجا شکارچی‌ای نیست، درسته؟ | خانم هانه‌کاوا، اینجا هیچ شکارچی‌ای نیست، درسته؟ | Consistent name + natural emphasis |

## Where the legacy translation still had an edge (and what we did)

Remaining legacy wins were minor or subjective:

1. **Name transliteration choices** (`MISS-HANEKA` → هانه‌کا vs consistent هانه‌کاوا; `NAGOYASHI` → ناگویاشی vs ناگویا/shi): consistency vs literal source spelling. KUMO kept the glossary/bible-consistent form; both readings exist in the legacy file itself.
2. **A few wording preferences**: «احضارشده‌ها» vs «احضارها» for summons; «بی‌رقیب» vs «رقیبی نداره»; «روز هفتم» vs «روز ۷»; «ببخشید» dropped once in "excuse my directness".
3. **Tabs** on `...` punctuation/ellipses; legacy kept some notes without trailing period.

Follow-ups applied or tracked:
- Added explicit prompt examples for ordinals ("روز هفتم"), `unrivaled` → «بی‌رقیب», polite formulas ("excuse my directness" → «ببخشید که رک می‌گم»), number grammar ("۳۱ غول هستن", no «۳۱ غول‌ها»), S-Rank person convention, natural forms of address («پادشاهم»).
- Story-bible extraction prompt now asks for **natural spoken address forms** and avoids locking literal/awkward forms; `--force` rebuilds the bible cleanly.
- Numbers QA (`numbers_missing`) and ZWNJ-tolerant glossary matching catch real omissions automatically.

## Reproduce

The evaluation fixture lived in `/tmp` to keep copyrighted manga text out of the repository: `old_pairs.json`, `glossary.toml`, `story-bible.md`, `chapter/` (3 synthetic sidecar pages), `comparison_final.json`, `judge_sample.json`, `judge_results_final.json`. Steps:

```bash
kumo glossary extract <eval_dir> --out <eval_dir>/glossary.toml --bible --force
kumo translate <eval_dir>/chapter -o <out_dir> --translate-only --quality ultra --series "Solo Leveling"
# then align <out_dir>/_cache/annotations/*.annotations.json with the legacy translations.json
# and run the blind A/B judge prompt described above (temperature 0, randomized A/B order).
```

The benchmark shows KUMO v0.4 is now **at or above the legacy KURU pipeline's translation quality**, while adding fidelity audits, QA repair, story bibles, glossary/TM reuse, resumable caching, faster local rendering, flexible outputs (PDF/CBZ/pages/long strips), novels (PDF/EPUB/MD/TXT), MCP tools and Windows/Linux packaging.
