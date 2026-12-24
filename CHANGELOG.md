# Changelog

## Unreleased — long-run resilience

- **VLM OCR truncation recovery**: `max_tokens` raised to 8192 (configurable via `VLM_MAX_TOKENS`)
  and `_parse_items` salvages complete objects from a truncated JSON array, so dense OCR bands no
  longer fail a whole chapter after retries.
- **Tiny/invalid source pages are skipped** (spacer strips like 800x15 or tiny CDN placeholders)
  instead of aborting extraction of the entire chapter.
- **Offload worker retries a failed chapter before moving ahead**, preventing later prepared
  chapters from filling the done-marker cap while a missing frontier chapter stalls publishing.
- **Ancient Sovereign rendering fixes**

- **Clean page cuts in slices mode**: page boundaries are chosen at any gap between text boxes
  (not only at source slice seams) and prefer >=40px clearance, so a bubble or its spiky halo is
  never sliced across two KUMO pages (this previously left half a poem/bubble behind at a page edge).
- **Bubble boxes stay inside bubble paper**: `snap_and_promote` snaps single bubbles to an inset of
  the enclosed paper body instead of the full bounding rectangle, keeps VLM/local-OCR boxes for
  merged overlapping bubbles, and trims overlapping final boxes apart while preserving the smaller
  bubble — no overlapping translations or flat-filled rectangles on busy artwork.
- **KUMO `paper_background` samples the central text-box area** rather than padding outside the
  box, so surrounding artwork no longer pollutes the paper colour median (which made cleanup leave
  original English text ghosting under the translation or repaint a bubble flat blue).
- **Dark/busy bubble detection** requires genuinely dark paper (or very high dark fraction), so a
  white bubble whose box includes some artwork stays a cleaned speech bubble instead of becoming a
  dark narration plate; narration plate padding is tighter; Tapas/Kuaikan content-advisory lines
  (`THIS EPISODE CONTAINS...`, `• SEXUALITY • SEXUAL HARASSMENT`) are filtered as credits.
- **Repeated system/effect banners** (e.g. a tiled `DEFEATED XUAN LAN IN ONE HIT!` effect across a
  panel) are left as original artwork instead of translating every tile into overlapping plates;
  local OCR relocation is only spent on mixed/unsure boxes (clean light or dark VLM boxes are
  trusted), keeping dense chapters fast on shared CPU.
- **Long-series disk backpressure** (`OFFLOAD_MAX_DONE` / `KUMO_PULL_MAX_BACKLOG`, helper cleanup
  after import) and **80 JPEG quality** with 640px render inputs are documented for Ancient
  Sovereign; new Python tests cover overlap resolution, box helpers and advisory filtering.

## v0.9.5 — 2026-12-21

- **New series: The Ancient Sovereign of Eternity / برترین حاکم باستانی** — complete config, glossary and story bible under `pipeline/series/ancient-sovereign` (594 chapters, ongoing; promo chapter 0 skipped). Ready for Telegram + D1 + archive publication.
- **Direct sources expanded (no KURU proxy)**:
  - **MangaRead** (`source: "mangaread"`, WordPress Madara theme) for Solo Leveling (`solo-leveling-manhwa`, 200 chapters, chapter `93_1` mapped to key `93`).
  - **TopManhua** (`source: "topmanhua"`, single/double-quoted Madara markup) for latest/fallback chapters.
  - **Vortex Scans** (`source: "vortex"`) chapter list + reader pages.
  - **MangaDex at-home** chapter override for one-off missing chapters (non-browser `User-Agent` + chapter UUID/URL).
  - `source_fallback` in `series.json` merges a secondary provider for missing/locked/forced chapters, and `overrides` maps any chapter key to an explicit chapter URL; `skip_chapters` removes promo/non-story entries from both runner and offload worker. Chapter/image dispatch is host-aware.
- **Full-colour manhua / webtoon slicing quality (slices mode)**:
  - Per-page `snap_and_promote` for sliced chapters (previously full-page only), with fixes: the `work` variable bug that silently disabled light-paper `freespeech` promotion; duplicate-component protection (two different texts can never snap to the same bubble/background); leaky page-background rejection; centre-shift suspicion; and **local RapidOCR verification** of suspicious VLM boxes on a crop around the box, using trigram matching to locate the true text lines before snapping/fallback. Good for full-colour pages where VLM boxes are shifted or a white cloak/panel can hijack a box.
  - Dark/busy speech bubbles (white text on black/heavy art) become opaque narration plates so original lettering is fully hidden; narration/free boxes get generous plate padding so shifted white-on-dark captions never leave English ghosts.
  - **No automatic page dropping**: Tapas/Vortex cover+credits pages are merged with the opening story panel in the same 5000px image, so meta-only pages are preserved (credit boxes are filtered instead of deleting story art).
  - Dominant-width canvas selection in slice stitching (a single wide credit/banner page no longer upscales the whole chapter); clean-seam grouping now caps page height at a slice seam instead of producing 20k+ tall pages; extra alternate bands use a sensible small height for 2400px bands.
  - Robust band OCR: each overlapping OCR band is processed independently; failed bands are retried in separate rounds instead of aborting the chapter and leaving orphaned futures running. VLM OCR uses 8 retries per band.
- **Long-run autonomy & disk hygiene**:
  - `app01_pull.py` now consumes the helper's prepared chapter + done marker after a validated import, so helper disks stay bounded during long series (no manual cleanup needed).
  - `cleanup_published.sh` now scans every series' published chapter directories generically.
  - Queue orchestrator accepts `KUMO_HELPER_SSH` with a full ssh command (quoted unit Environment) and skips stale offload cleanup when unset.
  - All 68 Rust and 26 Python tests pass; clippy/fmt clean.

## v0.9.4 — 2026-12-21

- **Autonomous, self-healing production pipeline**:
  - QA and min-font gate findings are now **non-blocking warnings** (`qa_warnings.json` / `render_warnings.json`): a single strict-glossary/number edge case can no longer stop the runner, renderer or helper workers; translation and publishing continue while issues are logged for review.
  - JJK / Chainsaw Man default to `delegation: "none"` so the main runner processes every chapter itself; an unreachable helper host can no longer leave delegated chapters missing while the publisher waits forever.
  - Offload extraction workers now **requeue failed chapters with backoff** instead of marking them permanently failed (transient disk-full / network / 429 failures self-heal on later passes).
  - Added a persistent `kumo-cleanup` systemd user service (`pipeline/cleanup_published.sh`) that removes already-published chapter work directories to prevent disk exhaustion during long queues.

## v0.9.3 — 2026-12-20

- **Renderer: shape-aware bubble typography** — speech bubbles now fit text inside the ellipse inscribed in the snapped bubble box with adaptive wrapping widths (largest readable font), reject layouts that split words across lines, and keep rectangular narration/caption boxes on rectangle fitting (`kind: "free"`). Optional `[render] colored_shouts = false` keeps manga lettering consistently black instead of turning all-caps lines red; `[render]` presets for JJK/CSM set this.
- **Cleaner safety (no more damaged art)** — light-paper cleaning detects leaked bubble interiors (open tails / page-background bleed) and falls back to cleaning only inside the text box, so neighbouring artwork (character drawings, speed lines, borders) is never erased. Light halo extent bounded, coloured/floating text boxes are classified by dark-vs-light background sampling (dark panels get opaque narration plates).
- **Accurate bubble boxes & complete OCR** — VLM OCR prompt now also captures chapter title banners, bullet lists, notes, captions and bonus titles; boxes are snapped to the actual enclosed paper bubble component (tail trimmed) and rectangular boxes are distinguished from ovals. Free-text on light paper becomes rectangle-fitted `free` text; dark white-on-black captions stay narration plates. Filters keep multi-word captions (`HELP PEOPLE.`), stop dropping genuine chuckles (`HEH ...`), and no longer misclassify `RAW STRENGTH` as a scanlation raw credit.
- **Render robustness**: render-time AI auto-shorten requests are capped at 20s so a slow/rate-limited API can never freeze a page.
- **Number QA accepts Persian clitics & thousands separators** — a Persian number word with an attached clitic/suffix (e.g. «یکه» = یک + است, «یکی»، «دوتا»، «سومی‌ها») now satisfies `numbers_missing` without false blocks, and grouped numbers (`,` / `٬` / `،` / `'`) are compared by value so «۱۰٬۰۰۰٬۰۰۰» matches `10000,000`; genuinely lost numbers still fail. Composite Persian number words (e.g. «بیست‌وششمین» = 26th) and symbolic/math formula lines (e.g. `S = ½ + ¼ + ⅛...`) are accepted instead of false `numbers_missing` / `untranslated` blocks. Glossary QA enforces only the longest matching term when entries overlap (specific «Kyoto Jujutsu High» / «Tokyo Jujutsu High»), and the generic «Jujutsu High» entry was dropped so city-agnostic mentions stay natural. Regression tests added; all 68 Rust and 16 Python tests pass.

## v0.9.2 — 2026-12-20

- **Glossary QA accepts natural Persian inflection**: plural/singular stems (e.g. source «Jujutsu Sorcerers» ↔ «غیرجادوگر جوجوتسو», «Lances» ↔ «لنس»), attached prefixes, and optional ezafe/plural markers (`ی`, `ها`, `های`) now satisfy the glossary target while genuinely missing terms still fail. Fixes false `glossary_missing` QA blocks on JJK/CSM chapters. Regression test added.

## v0.9.1 — 2026-12-20

- **Direct source downloads independent of the KURU proxy (`pipeline/source_direct.py`)**: MangaPill series (`source: "mangapill"`, e.g. JJK `2085/jujutsu-kaisen`, Chainsaw Man `723/chainsaw-man`) now fetch chapter lists, page lists and CDN images directly; with `KUMO_OCR_BACKEND=vlm` extraction needs no KURU login/proxy at all (`KUMO_DIRECT_DOWNLOAD=0` restores KURU). Works from the offload helpers as well as the main host.
- **VLM OCR extraction hardening**: retries HTTP 429 with `Retry-After`-aware backoff (5 attempts); prompt asks for full bubble boxes and no duplicates; band height/step are env-tunable; duplicate readings from overlapping bands are merged by normalised text + box proximity while genuine far-apart repeated lines survive; extra scanlation credit patterns (`Color by:`, `QC by:`, `Editors:`, `Designers:`, production managers, support notices) are filtered.
- **Translation-memory safety**: fuzzy TM lookup now only accepts punctuation/spacing/case/elongation differences with identical word tokens, so near-identical lines with a different name or noun (MICA vs AYA, LANCES vs WITCHES) are translated fresh by AI instead of silently reusing the wrong translation. Regression tests added.
- **Reliability fixes for long production runs**: render/QA gates aggregate external blocking QA correctly while tolerating duplicate-only KUMO `qa_remaining` on all runner/helper workers; render-only helpers disable network-dependent AI `auto_shorten`; `publish.py --replace` uploads the replacement before deleting the old Telegram message; the queue orchestrator stops stale helper offload units when advancing series. All Rust and Python tests pass.

## v0.9.0 — 2026-12-20

- **KUMO Studio dashboard v4 (major UI redesign, English + فارسی RTL)**:
  - New application shell with a polished sidebar navigation (Workspace / Library / System), sticky glass top bar, refined stat cards, SVG icon system and consistent spacing/typography across every card.
  - **Midnight & Paper themes**: instant dark/light toggle persisted in the browser (`?theme=light` and `?lang=fa` URL overrides too), carefully tuned contrast in both themes.
  - **Lightbox previews** for rendered pages (click any thumbnail), **Ctrl/Cmd+Enter** shortcuts to start manga/novel jobs, active-section navigation, neutral cross-platform path hints, platform badge (Windows/Linux/macOS) in the sidebar.
  - New KUMO brand mark + favicon, icon set and refreshed documentation screenshots.
- **Windows release brought to parity and beyond**:
  - `kumo studio` on Windows now opens the dashboard in a clean **native-style app window** through Microsoft Edge / Google Chrome `--app` mode (falls back to the default browser, or set `KUMO_BROWSER=default`).
  - Classic `cmd.exe` / PowerShell consoles get **UTF-8 output (code page 65001)** and **ANSI virtual-terminal colours**, so Persian text, emoji and the interactive TUI look right even when double-clicking `kumo.exe`.
  - The KUMO icon is embedded into `kumo.exe` (via a small Windows SDK resource step in `build.rs`) and shipped as `kumo.ico`; the PowerShell installer downloads it and assigns it to the Start Menu and Desktop shortcuts.
  - Release CI now runs an offline `kumo demo` smoke test on Windows (same as Linux) and attaches the icon asset; Windows installer supports `KUMO_REPO` / `KUMO_INSTALL_DIR` overrides.
- **Privacy cleanup for sharing**: removed personal channel/creator defaults and all private server hosts, IPs, usernames and SSH defaults from the production pipeline scripts/docs; helper sync is configured through `KUMO_MAIN_HOST` / `KUMO_MAIN_KEY` / `KUMO_MAIN_BASE` / `KUMO_OFFLOAD_HOST` / `KUMO_HELPER_SSH`. End-page handles are omitted unless configured; renamed helper modules (`helper_sync.py`, `helper_worker.py`, `pull_worker.py`).


## v0.8.7 — 2026-12-20

- **Number QA accepts Persian number words**: small source numbers may be rendered as natural Persian cardinals/ordinals («2ND DIVISION» → «لشکر دوم»، «3» → «سه») without triggering a false `numbers_missing`; digits remain accepted and genuinely dropped numbers still fail. Adds regression test; 59 Rust tests pass.


## v0.8.6 — 2026-12-20

- **Bubble-cleaning pass cascade fix (render speedup)**: light-paper bubbles now stop the threshold cascade as soon as the strictest pass yields a qualifying glyph core (the residual paper-deviation pass already cleans the entire bubble interior in the cleanup zone, so lower-threshold passes were pure wasted CPU); dark/glowing bubbles keep the solid-core requirement. 58 Rust tests pass.


## v0.8.5 — 2026-12-20

- **Faster bubble cleaning (render speedup)**: glyph-core segmentation stops at the strictest threshold pass that already captures a solid glyph core (≥8% of the text box) instead of running all five full-crop passes; anti-aliasing, soft glow and low-contrast remnants are still erased by the residual paper-deviation pass. Cuts render CPU per chapter substantially with identical normal-bubble output; 58 Rust tests pass.


## v0.8.4 — 2026-12-20

- **Glossary QA ignores optional Persian diacritics/tatweel**: source-level ZWNJ/space folding now also strips Arabic harakat, superscript alef and tatweel, so «اِلی» satisfies the glossary term «الی» (fixes a false `glossary_missing` block on TBATE ch174). Adds a regression test; 58 Rust tests pass.


## v0.8.3 — 2026-12-20

- **Disable hidden reasoning tokens for thinking-capable models** (`[ai] disable_thinking = true`): tokenrouter's DeepSeek V4.1 Flash free model was spending most of its output budget on hidden `reasoning_content` (e.g. 70 of 82 tokens on a one-line prompt), causing minutes of latency and rate limiting per chapter. KUMO now sends `"thinking": {"type": "disabled"}` when configured (with automatic retry without the field if a server rejects it with HTTP 400). Tiny-prompt test: 20.6s / 82 tokens → 4.3s / 9 tokens. Combined with v0.8.2 cross-page batching this cuts translation time without changing the model, ultra quality passes, glossary or story bible.


## v0.8.2 — 2026-12-20

- **Cross-page batch translation (major speedup, same ultra quality)**: `translate` / `translate-only` now loads all pages' bubbles and translates the whole chapter as one batch (60-bubble chunks) instead of repeating the system prompt, glossary, story bible and all 5 ultra stages for every ~7-bubble page. This cuts LLM calls and prompt overhead by ~5–10×, gives the model full chapter context across chunks, and writes the combined results back to each page's annotation cache before rendering. `annotations-only`, `--force`, per-page render, overflow auto-shorten and translate-only reports are preserved; 57 Rust tests pass.


## v0.8.1 — 2026-12-20

- **Smarter glossary QA matching**: multi-word Persian glossary targets now pass when a few natural modifier words appear between the target words (e.g. «آکادمی معروف زایرس» satisfies «آکادمی زایرس», «آرتورِ جوان لیوین» satisfies «آرتور لیوین») instead of falsely blocking chapters with `glossary_missing`. Single-word targets stay strict, missing target words still fail, and regression tests cover both cases.


## v0.8.0 — 2026-12-19

- **Arbitrary-bubble cleaner hardening**: light bubbles no longer fall back to rectangular cleanup when glyph-core segmentation finds nothing (e.g. very low-contrast or outlined lettering); they always use the shape-agnostic paper-interior residual mask. Paper tolerance adapts across 58→175 RGB only when needed so irregular, tinted and gradient bubbles are cleaned cleanly without leaking outside their outline. New tests cover low-contrast text and a diamond-shaped bubble with coloured glow.
- **Story-aware typography profiles** (`[render] style_preset`): `manhwa` (default), `manga` (tighter line rhythm, stronger contrast halo on busy art, more lines), `literary` (softer Vazirmatn Regular body, airier leading for story-heavy works). Per-series `series.json` can set `render` overrides (runner patches the per-series `config.toml`).
- **Flexible text fitting & stretch**: tall/narrow bubbles get a dynamic line cap (up to 18 lines) instead of shrinking to a fixed 6-line box; optional bounded horizontal condensing (`auto_condense`, `min_hscale`, default 0.88) lays text out in a wider virtual column and scales it to the bubble so long lines stay larger and inside the box. New regression test verifies scaled text never leaves its rectangle.
- **Multi-series production pipeline** (`pipeline/`): one runner for manhwa/manga/novels with series configs, stitched-slice band OCR + voting, per-series TM/state, QA/render gates, Telegram/D1/index/archive publisher, and bounded offload workers. Ships TBATE series assets; includes offline Python tests wired into CI.


## v0.7.2 — 2026-12-19

- **Smarter shout classification**: long all-caps narration/caption boxes that merely quote an exclamation (e.g. `…WOULD EXCLAIM, "I SAW THE LIGHT!"…`) are no longer styled as short shout display lettering (which shrank long captions into tiny red text). Shouts remain short punchy lines; shout/profane bubbles allow up to 6 lines instead of 4.
- **Multi-series production pipeline**: added generalized `pipeline/` (comic/manga/manhwa + novel adapters, per-series config, stitched slice OCR with overlapping-band voting, publisher/D1/archive support, bounded offload helper worker) and the TBATE series assets.


## v0.7.1 — 2026-12-19

- Light-bubble adaptive halo cap raised from 110px to 240px so very large stylized lettering effects/shadows (e.g. diagonal scream bubbles) are fully erased before Persian text is drawn. Production extractor additionally skips tall near-square stylised SFX art that cannot be safely cleaned without touching the bubble outline/art.


## v0.7.0 — 2026-12-19

- **Leak-proof light-bubble cleaner (no ghost shadows / no background bleed)**:
  - Light bubbles now build a bubble-interior mask by flood-filling paper-coloured pixels from the text box and filling enclosed holes (glyphs, drop shadows, speed streaks, coloured glow). The bubble outline and outside artwork are reachable from the crop border and therefore never cleaned.
  - Cleaning region is expanded by an adaptive halo around the OCR text box (bubble-interior only) and every interior pixel that deviates from the locally estimated clean paper is erased and harmonically inpainted. This removes wide comic shadows/streaks that extend well beyond the tight OCR box, fixing residual ghost lettering (e.g. ch. 136 opening bubble) while keeping gradients and outlines intact.
  - Non-paper pixels can no longer leak into the fill through outline gaps: tight paper tolerance + interior flood fill, verified on real bubbles (ch. 130–139) with synthetic regression tests for wide shadows, tinted gradients and preserved outlines.
- **Translation pipeline / OCR completeness hardening** (production scripts): dense overlapping KURU OCR bands, boundary-truncation recovery pass, majority-vote de-duplication, SFX/hallucination filters and credit/meta filtering.


## v0.6.2 — 2026-12-19

- **Light-bubble shadow / coloured glow cleanup**: for light paper bubbles the cleaner now estimates local paper from paper pixels outside a zone around the glyph cores and erases every allowed pixel in that zone whose colour deviates from the local paper estimate. Drop shadows, coloured/white glows and outlined white fills are completely removed (e.g. black text with grey shadow, red text with purple glow, purple aura in white bubbles), while tinted gradients remain untouched and bubble outlines / artwork are protected. Verified on ch. 130–134 bubble crops.

## v0.6.1 — 2026-12-18

- **Cleaner hardening after real-chapter visual QA**:
  - union of enclosed glyph components across the threshold ladder (dim/glowing words that only appear at lower thresholds are fully erased, while glows cannot merge with bubble outlines),
  - glyph cores are clipped to the text box so dark arcs of bubble outlines crossing the crop border are never erased,
  - dark/glowing bubbles use the mean of the darkest 12% of their own paper pixels as the true paper tone (a median skewed by glow could turn black paper brown and leave a rectangular patch) and a uniform-paper path when the glow fills the whole bubble,
  - light tinted bubbles estimate local paper from a ring around the cores and grow only through genuinely deviant pixels (white fill inside outlined captions erased; tinted gradients untouched).
- Re-verified on ch. 130–134 bubble crops: no ghost English, no rectangular fill patches, no outline notches, no background bleed.

## v0.6.0 — 2026-12-18

**Precision lettering removal — like erasing glyphs by hand, not dropping rectangles**
- **Two-phase rendering** in `render.rs`: every bubble's original lettering is erased first (against the untouched page) and all Persian text/plates are drawn in a second pass. Adjacent/overlapping bubbles can no longer wipe each other's translated text or blend backgrounds together.
- **New high-precision cleaner** (`clean_bubble_lettering`):
  - Robust paper colour = per-channel median over the padded text box (no longer fooled by large bright/white lettering filling a tight OCR box, so dark bubbles get light text instead of black-on-dark).
  - Adaptive strict glyph segmentation restricted to the text box, enclosed-island filtering and thin-line rejection; bubble outlines, artwork and neighbouring bubbles are protected.
  - Two cleaning regimes: dark/glowing bubbles & system panels estimate clean paper from surrounding paper-coloured pixels and erase contiguous glyph + glow zones; light tinted bubbles estimate local paper from a ring around the glyph cores and grow only through pixels that truly deviate (including white fill inside outlined lettering), stopping at tinted paper.
  - **Multi-scale pyramid harmonic inpainting** fills only the erased pixels using only that bubble's own paper colours (no rectangular flat fills, no colour bleed from outside the bubble, no ghost lettering).
  - Opaque glass plates for narration/SFX boxes fully hide original art lettering.
- **Balanced PDF sheet splitting**: pages taller than the 12,000 pt sheet limit split into equal-height sheets (e.g. two ~6.2k pt sheets) instead of `12000 + tiny strip` leftover pages.
- New regression tests: light tinted bubble gradient is preserved outside the glyphs, tight/thick/border-touching lettering is erased.
- Verified on Solo Leveling ch. 130–134: bubbles, glowing dark bubbles, tinted white bubbles, gradient system panels and chain bubbles render cleanly with no ghost text and no rectangular patches.

## v0.5.2 — 2026-12-18

**Render engine: clean tight/glowing lettering + readable system panels**
- **Lettering cleaner rewritten**: the mask now uses distance from the dominant paper/panel colour (not just local blur), so thick/glowing glyph interiors no longer survive as ghosts; the border-touching blob rejection was removed (tight OCR/vision boxes previously rejected whole text lines); erased pixels are filled by row/column interpolation (or flattened to the paper colour for dense masks) and dilated 5px to swallow glow/antialiasing. No ghost text, no flat black blobs on gradient panels.
- **System/status panels**: allow up to 18 wrapped lines instead of 6, so multi-paragraph system windows pick a readable font size (ch. 130 panel went from 8px overflow to a clean readable layout).
- Regression test `cleans_tight_bold_lettering_without_ghosts` covering thick fills and border-touching glyphs.

## v0.5.1 — 2026-12-18

- **QA fix**: stat-only system lines whose translation has Persian digits and Latin HP/MP labels (e.g. `[MP : 109,433]` → `[MP: ۱۰۹٬۴۳۳]`) are no longer misreported as `untranslated`. Genuine untranslated speech and unchanged sources are still flagged; added regression tests.

## v0.5.0 — 2026-12-18

**Translation quality at the ceiling**
- **Back-translation verification (ultra)**: the current Persian lines are translated back to literal English without seeing the source, then compared against the original English to catch added/omitted details, wrong subject/tense/negation, numbers, singular/plural and altered nuance; only drifting lines are returned as corrected Persian with the full story context.
- Ultra pipeline is now: draft → fidelity audit → senior editor review → critique/revise → **back-translation verify & fix** → up to 2 QA repair rounds. `qa_remaining` stays in the report.
- QA heuristics extended with `numbers_missing`; all existing checks (untranslated/Persian/glossary/ZWNJ/leftover English/length/duplicates) remain free and Rust-side.

**Human-in-the-loop & learning**
- **Dashboard Translation Editor & Learning card**: load a translated chapter's `_cache/annotations`, edit any Persian line in place, save — KUMO atomically updates the cache (with source-text conflict checking so a changed file is never overwritten with the wrong line) and teaches the translation memory.
- New **`kumo learn <path>`** CLI / **`kumo_learn`** MCP tool: learn from edited annotation caches, sidecars or novel chapter caches into `~/.kumo/tm.json` (bilingual report, JSON output).
- New **`kumo qa <path>`** CLI / **`kumo_qa`** MCP tool: free heuristic QA over cached annotations/sidecars without AI calls; auto-discovers `glossary.toml` or accepts `--glossary`; `--json` and `--strict` (non-zero exit on issues) for CI/agents.
- **MCP** now exposes **18 tools**; `kumo_glossary_extract` accepts `bible: true` to generate/update `story-bible.md` together with the glossary.

**Vision & input robustness**
- **Parallel vision prefetch** (`ai.vision_concurrency`, default 2, range 1–4): pages without cache/sidecar are annotated concurrently before translation, speeding up multi-page chapters while replaying logs in page order; annotation-only runs benefit too.
- **Recursive slice splitting**: if a tall vision slice still fails after corrective retries, it is split into overlapping halves recursively instead of failing the chapter.
- **Annotation sanitizer**: normalises reversed/clamped boxes, drops degenerate/empty/junk entries, clamps rotation to ±45° and normalises bubble kinds — applied to vision replies, sidecars and caches.
- Extra image formats: **GIF, BMP, TIFF** (plus JFIF) alongside PNG/JPEG/WebP.
- **PDF bookmarks / outlines** for novels (Unicode chapter titles, `/PageMode /UseOutlines`, clickable TOC in readers) and **zero-copy CBZ writing** (page buffers borrowed, no duplicate JPEG table).

**Tests & docs**
- 48 unit/integration tests (added: annotation sanitizer, QA numbers check & path report, learn from caches, PDF bookmarks); 43 browser UI checks including the new editor; CI on Ubuntu + Windows, static musl Linux & Windows release binaries.

## v0.4.0 — 2026-12-18

**Quality engine & story bible**
- New `[style].quality` / `--quality fast|balanced|high|ultra` (translate, series, novel, MCP, dashboard setting). `balanced` (default) = draft + heuristic QA + targeted repair; `high` adds **fidelity audit** + **senior editor review**; `ultra` adds **ruthless critique/revise** + up to 2 QA repair rounds.
- **Fidelity audit** (high/ultra): low-temperature bilingual meaning check that corrects mistranslations, added/dropped details, wrong numbers or singular/plural, lost joke points.
- **Story bible (`story-bible.md`)**: auto-discovered like `glossary.toml` and injected into manga + novel prompts; generated/updated with `kumo glossary extract <input> --bible` (setting, tone/comedy, characters & speech voices, running gags, continuity notes). `--force` rebuilds cleanly; `--bible FILE` overrides.
- **Heuristic QA** (`src/qa.rs`, free, Rust-only): catches untranslated/identical lines, missing Persian output, missing glossary terms (ZWNJ-tolerant), dropped numbers (`numbers_missing`), leftover English, too-long/too-short translations, accidental duplicates. Flagged lines are repaired with their exact problem list; reports now include `quality_mode` and `qa_remaining`.
- **Prompt overhaul**: fidelity-first rules; register per speaker/scene (casual dialogue AND narration use natural spoken contractions in colloquial mode; formal speakers/scenes stay written); natural forms of address («پادشاهم»، «هیونگ‌نیم»); Persian number grammar (no «۳۱ غول‌ها»); S-Rank/rankers/ordinal/scanlation-shorthand conventions; richer EN→FA style examples; page **look-ahead** context.
- **Persian orthography polish** on all AI output: Arabic ي/ك/ة → Persian ی/ک/ه, tatweel removal, `? ;` → `؟ ؛`, Persian comma between Persian words, Persian digits, spacing cleanup (ZWNJ preserved).
- **Resilient model output handling**: JSON parser tolerates Persian-guillemet pseudo-JSON (`[«...»]` → `["..."]`); glossary & story-bible extraction retry on invalid/truncated output with higher token budget and compact-output guidance.
- **Novel quality**: same quality modes, story bible, look-ahead, fidelity-guarded review + critique + QA repair for paragraphs, Persian polish, and post-review/QA TM writes.
- **`--translate-only`** (translate/series/MCP): translate and update cache/TM/report without rendering — review text first, then render from cache with no extra AI translation calls.
- **More robust inputs/rendering**: sidecar field aliases (`kind`, `source`, `box`, `translation`, `angle`); extra image formats gif/bmp/tiff; rendered pages taller than JPEG limits (>65,000 px) are split into safe sheets; ultra-long novels/paragraph pagination unchanged.
- **Benchmarked against the legacy KURU pipeline on Solo Leveling ch. 135** (latest chapter it translated, same model): first pass tied (23 vs 24, 1 tie); after the quality refinements KUMO v0.4 wins **23 vs 15 with 10 ties** in a blind randomized A/B judge over 48 differing lines, and leaves only 2 no-Persian lines (pure ellipses) vs legacy 7. Full report: [docs/QUALITY_EVAL_CH135.md](docs/QUALITY_EVAL_CH135.md). Guide: [docs/QUALITY.md](docs/QUALITY.md).
- 44 unit/integration tests incl. QA heuristics, orthography polish, number checks, alias sidecars, JSON leniency; UI settings include the quality selector.

## v0.3.0 — 2026-12-18

**Novel / light-novel pipeline (`kumo novel`)**
- New end-to-end novel translator: input `.epub`, `.txt`, `.md`, `.html`/`.xhtml` (UTF-8/UTF-16 with BOM) or a folder of text files; chapter detection for "Chapter N", "Prologue", markdown headings, scene breaks.
- Dedicated literary prompt (natural dialogue + polished narration, idioms, honorifics, system windows), batched title translation, glossary/TM reuse with kind `novel`, optional AI review, automatic batch halving on failure, resumable per-chapter cache.
- Outputs: print-ready **A4 PDF** (real Persian typesetting via cosmic-text, cover, chapter headings, page numbers, running headers, dividers), **EPUB 3** (RTL, embedded Vazirmatn Regular/Bold, nav + NCX, cover), **Markdown**, **TXT**, optional preview pages.
- `kumo stats` and the dashboard now include novels; `[novel]` config section (page size, margins, font size, line height, quality, cover, page numbers, formats).

**Flexible, gorgeous outputs**
- New `[output] formats` + `kumo translate/series --formats pdf,cbz,pages,long`; **long-strip webtoon export** merges pages (normalising widths, splitting tall strips at 40,000 px), excludes the credits end page.
- PDF remains the primary high-quality output (Unicode title, honoured `max_width`); CBZ keeps `ComicInfo.xml`; per-page JPGs stay optional; UI has a **Long strip image** toggle and shows long strips as downloadable previews.

**Better bubbles in every state**
- **Rotated / tilted text**: optional `rotation` (degrees) in annotations, vision prompt and sidecar JSON; text and glass plates rotate together via premultiplied bilinear resampling.
- **Contrast halo** on busy artwork when text sits directly on detailed backgrounds (measured region busyness), glass plates for narration/SFX/thought, SFX included.
- Up to **two automatic shortening passes** for overflowing bubbles, re-rendering from a freshly loaded original page (also removes a full-page RGBA clone per page → lower peak memory).
- Persian digit localisation for AI output (bubble text, review, shorten, novel titles/paragraphs).
- Natural page sorting (`page2` before `page10`), hidden/junk file filtering (`._*`, `.DS_Store`, `__MACOSX`, `Thumbs.db`) for folders and CBZ/ZIP archives; stale `_source` extraction is cleared.
- Optimised inpaint diffusion (masked pixels only, reused buffers, no per-pass clones) and per-stage timing breakdown in `kumo-report.json`.

**Agent-first tooling (Linux / MCP)**
- **`kumo mcp`**: stdio Model Context Protocol server (JSON-RPC 2.0, zero extra deps) exposing 16 tools — `kumo_status`, `kumo_annotate`, `kumo_translate`, `kumo_series`, `kumo_novel`, glossary list/add/rule/extract, TM stats/search, `kumo_ideas`, `kumo_dream_plan`, `kumo_stats`, `kumo_doctor`, `kumo_ask` — with clean stdout, captured logs in results and JSON Schemas.
- **`--json`** machine-readable stdout for `translate`, `series`, `novel` (logs go to stderr); injectable log sinks across the pipeline.

**Windows & everyday UX**
- Double-click **`kumo.exe`** (or run `kumo` in a TTY): clean interactive colour menu (manga, series, novel, Studio, offline demo, doctor, setup wizard, Dream) — Enter opens Studio; non-TTY prints help.
- **`kumo studio`** starts the dashboard and opens the default browser automatically (Windows `start`, macOS `open`, Linux `xdg-open`).
- Native **file/folder pickers** in the dashboard (Windows PowerShell dialogs, macOS osascript, Linux zenity/kdialog) for inputs, outputs, glossaries and cover images; **Open folder** button reveals job outputs in Explorer/Finder.
- `scripts/install-windows.ps1` (downloads latest exe, adds to PATH, creates Start Menu + Desktop shortcuts, launches Studio) and `scripts/install-linux.sh`.
- Dashboard v3: onboarding checklist for first-run, missing-vision-model hint, **Novel card** with format checkboxes, previews & downloads (PDF/EPUB/MD/TXT/report), long-strip previews, output/novel settings, EPUBCheck-friendly output files, fully bilingual EN/FA RTL.
- `kumo-report.json`/`novel-report.json`; `scripts/` and new docs: [NOVEL.md](docs/NOVEL.md), [MCP.md](docs/MCP.md), [KURU_COMPARISON.md](docs/KURU_COMPARISON.md).
- 37+ unit/integration tests (novel splitting/HTML/EPUB roundtrip/mock pipeline, TM, glossary, rotation-safe helpers, MCP protocol, TUI helpers, natural sort, formats, long strip packing, ...); tested with 42 real-browser UI checks.

## v0.2.0 — 2026-12-17

**Translation quality & memory**
- Persistent **translation memory** (`~/.kumo/tm.json`): exact + conservative fuzzy reuse of previous lines across chapters without calling AI; `kumo tm stats|search|export|clear`.
- **Per-series glossaries** (`glossary.toml`): auto-discovered next to chapters / series root / output folder, merged with config glossary and style rules; `kumo glossary list|add|remove|rule|extract` with AI-assisted glossary building from cached annotations.
- **Auto-shorten** pass: lines that overflow their bubble at minimum font size trigger one AI shortening request and a clean re-render from the original page.
- **Corrective retries**: invalid JSON/shape from the model is shown back to it with the exact problem instead of blindly retrying; out-of-range bubble IDs can no longer panic.
- Scene history across pages, configurable tone (colloquial/formal), improved review pass and prompt rules for glossary fidelity.
- SFX are now translated and rendered; original lettering under translucent plates is cleaned so nothing ghosts through.

**Series & workflow**
- New `kumo series <folder>`: batch-translate every chapter folder / CBZ inside a series (glossary inherited from the series root, `--skip-existing`, summary + failure list).
- New `kumo stats` (aggregate history) and per-chapter `kumo-report.json` + `~/.kumo/history.jsonl`.
- CBZ archives now embed **ComicInfo.xml** (title, series, number, language, RTL manga flag, page count); PDFs carry proper **Unicode UTF-16 titles** and producer metadata.
- Crash-safe **atomic writes** for config, caches, PDF/CBZ and TM; stale rendered pages cleaned between runs.

**Dashboard (kumo ui) v2**
- Threaded request handling so slow AI calls never block job polling.
- Live **page previews** + downloads for PDF / CBZ / report JSON, job history, **cancel running jobs**.
- Full **settings editor** (AI, translation, render, branding, dream) with validation and env-key protection, plus **global glossary editor** and stats strip.
- Completely redesigned responsive bilingual EN/FA interface (RTL aware, keyboard accessible, reduced-motion friendly).

**Dream mode**
- Mines `TODO`/`FIXME`/`XXX`/`HACK` comments from source code in addition to notes/TODOs/pins.
- External agents run with **sanitized environment** (KUMO secrets, git/GitHub/publish tokens and cloud credentials stripped), mandatory safety rules appended to the prompt, and deadline-aware per-task timeouts.
- Morning report now includes local checkpoint (commit) counts.

**Under the hood**
- 25 unit/integration tests (TM, glossary, ComicInfo/PDF metadata, corrective parsing, UI config validation, Dream sanitizer, shell-quote-safe prompt passing & code TODO mining, atomic writes, ...).
- Release automation: Linux binary is now **statically linked (x86_64-unknown-linux-musl)** so it runs on any Linux distro regardless of glibc version; Windows build remains MSVC x86_64. Each release binary is smoke-tested (`--version`) during the build.
- `kumo --version` → 0.2.0.

## v0.1.0 — 2026-12-17

- Initial public release of **KUMO Studio** in Rust (Linux + Windows).
- Vision-AI or sidecar annotation pipeline; context-aware translation with Persian scanlation style guide & glossary.
- Pure-Rust Persian shaping/rendering (Vazirmatn, Lalezar, Noto Nastaliq Urdu), stroke-only diffusion cleanup, glass narration plates, contrast-aware colours, procedural end page.
- PDF + CBZ packaging, offline `demo`, bilingual EN/FA CLI & local web dashboard.
- `doctor` / `ask` AI debugging companion.
- `dream` mode (sleepytoken-inspired): idea mining, AI specs, external agent runner, git checkpoints, morning report.
