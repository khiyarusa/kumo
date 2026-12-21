//! Context-aware bubble translation using the configured OpenAI-compatible chat model.
//!
//! v0.4 quality engine: scene-aware batches, story bible, page look-ahead, glossary + rules,
//! translation memory reuse, corrective retries with batch halving, editor review (high),
//! ruthless critique & revise (ultra), heuristic QA + targeted repair (balanced+), auto-shorten
//! for bubbles that still overflow, and Persian orthography/digit polishing.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::model::Bubble;
use crate::qa::{self, QaIssue};
use crate::tm::TranslationMemory;

/// Normalise user quality setting: fast | balanced | high | ultra.
pub fn normalize_quality(q: &str) -> &'static str {
    match q.trim().to_lowercase().as_str() {
        "fast" | "draft" | "off" | "none" => "fast",
        "high" | "quality" | "review" => "high",
        "ultra" | "max" | "best" | "extreme" => "ultra",
        _ => "balanced",
    }
}

fn style_rules(cfg: &Config, bible: &str, lookahead: &[String]) -> String {
    let target = cfg.target_language.trim().to_lowercase();
    let mut s = String::new();
    if target.starts_with("fa") {
        let tone = cfg.style.tone.trim().to_lowercase();
        let tone_line = if tone == "formal" {
            "Tone: use polite, fluent written Persian (فارسی رسمی و ادبیِ روان) for narration, captions and formal dialogue; keep dialogue natural, not archaic."
        } else {
            "Tone: natural, fluent, colloquial scanlation Persian (فارسی محاوره‌ایِ خودمونی و روان). In this default mode BOTH dialogue AND narration/captions use natural spoken narrative forms (e.g. می‌کردن، بودن، نداشتن، کمک کردن، داشتن... می‌کردن، هیچ شانسی نداشتن) — avoid stiff bookish past forms like می‌کردند/داشتند/نداشتند/نمی‌شد. Keep drama and epicness in word choice and rhythm, not in bookish verb endings. Only explicitly formal speakers, officials, royal documents or scenes marked formal in the story bible use written forms."
        };
        s.push_str(&format!(r#"You are KUMO, an award-winning Persian manga/manhwa translator and scanlation editor. Translate every English line into {target_label}.
CORE RULES:
1. {tone_line}
2. Read the whole batch first and infer the scene: who speaks, to whom, their relationship, power dynamic and emotion (calm, panic, anger, mockery, teasing, sarcasm, threat, grief, comedy). Every line must sound like THAT character in THAT moment.
3. FIDELITY FIRST: translate every detail and nuance faithfully. Never add words, actions or explanations that are not in the source; never drop details; preserve singular/plural, numbers, names, who-did-what and exact meaning (e.g. "validated" = تأیید شدن، not تخمین; "the remaining giant" singular stays singular). Meaning may be rephrased idiomatically but never changed.
4. Translate jokes, puns, roasts, taunts, sarcasm, idioms and wordplay so the Persian lands with the same effect and humour — never word-for-word translationese, never explain the joke.
5. Write like the best Persian scanlations: idiomatic rhythm, natural contractions, varied wording, proper Persian punctuation (، ؛ ؟ ! … «»), correct ZWNJ (نیم‌فاصله). Avoid stiff literary words in casual speech and avoid slang in formal narration.
6. REGISTER: match each speaker and scene. Casual dialogue between friends/allies/teammates MUST use natural spoken contractions and forms: می‌کنن (not می‌کنند)، شدن (not شدند)، می‌آن/میان (not می‌آیند)، سایه‌هات/برات/باهات (not سایه‌های شما/برای شما). In default colloquial mode, narration/captions ALSO use conversational past forms (می‌کردن، بودن، نداشتن، کمک کردن) like top Persian scanlations. Formal reports, officials, royals, strangers, respectful/ceremonial scenes or `formal` tone keep polite/written Persian (می‌کنند، شما، بفرمایید). Do not make casual lines bookish or formal scenes slangy.
7. Insults/profanity: match the force with natural Persian slang (عوضی، آشغال، حرومزاده، لعنتی، گند بزنم...) — no censorship, no exaggeration.
8. System/UI/stat/quest windows: concise and clean, consistent terms (اعلان، لول‌آپ، کوئست، پاداش، مهارت، [اثر: ... فعال شد.]، سطح، خستگی، شغل، HP/MP). Persian digits; keep HP/MP and rank letters E/D/C/B/A/S Latin.
9. Honorifics and forms of address (hyung/nim/agassi/san/chan/...): adapt naturally into Persian address (e.g. آقای..., خانم..., داداش..., رئیس...) unless the story bible says otherwise; keep the character's name exactly per glossary. In casual speech prefer natural forms like هیونگ‌نیم/برادر.
10. Never leave whole phrases in English. Keep only names/skills established by the glossary/story bible and Latin ranks/HP/MP; transliterate or translate everything else.
11. Scanlation shorthand & conventions: QC/N, TL/N, TN => «یادداشت:» (no extra words); NOVEL CH.172-174 => «فصل ۱۷۲-۱۷۴ رمان»; S-Rank(s) as a person => «شکارچی رتبه S» (plural «شکارچی‌های رتبه S»، never bare «رتبه Sها»); "rankers" => «شکارچی‌های رده‌بالا» (never «رنک‌دار»). Write small ordinals as words (روز هفتم، بار سوم) unless it is a stat/number list. In dialogue prefer commas over semicolons.
12. Persian grammar with numbers: never attach «ها» to a noun after a number — «۳۱ غول» not «۳۱ غول‌ها»، «۱۶ شکارچی رتبه S» not «۱۶ رتبه Sها». Use natural verb agreement («۳۱ غول هستن»، «۱۶ شکارچی رتبه S هستن»).
13. Forms of address: prefer natural spoken Persian even when the story bible lists a literal meaning — e.g. shadows say «پادشاهم!» (respectful and natural، not stiff «پادشاه من»), friends use «هیونگ‌نیم/داداش»، and never use «شما» between close friends unless the scene is intentionally formal.
14. Keep spoken lines concise and bubble-friendly. Shouts stay punchy. If type is "sfx", return a short natural Persian sound word (e.g. دینگ، غرش، سووش، بوم، تیک).
15. Preserve line breaks (\n) if present and never merge or split bubbles.
16. Names, places and terms in the glossary MUST be used exactly as given; follow the story bible for voices, tone and continuity (natural spoken address forms from rule 13 take precedence over literal forms there).
17. Translate EVERY item and return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown fences, no numbering, no commentary.

STYLE EXAMPLES (EN => FA):
- "Don't get cocky, you brat." => "زیادی جو نگیرت، بچه!"
- "If you don't kill them, they'll kill you. That's how this world works." => "اگه تو نکُشیشون، اون‌ها می‌کُشَنَت. دنیا همین‌طوری می‌چرخه."
- "Tch... you're really starting to piss me off." => "تس... داری واقعاً اعصابم رو خرد می‌کنی."
- "He's on a completely different level." => "اون یه سطح دیگه‌ست، اصلاً قابل مقایسه نیست."
- "The giants are coming to Osaka right now!" => "غول‌ها همین الان دارن به اوساکا می‌آن!"
- "My king, another enemy has been defeated." => "پادشاهم، یه دشمن دیگه هم شکست خورد."
- "The other hunters are fighting the remaining giant alongside your shadows." => "بقیه‌ی شکارچی‌ها همراه سایه‌هات دارن با غول باقی‌مونده می‌جنگن."
- "Shadow soldiers around Japan assisted with defeating the giants." => "سربازهای سایه در سراسر ژاپن به شکست غول‌ها کمک کردن."
- "There are 31 giants and one of them is crossing the ocean to China." => "۳۱ غول هستن و یکی‌شون داره از اقیانوس می‌ره سمت چین."
- "We don't have enough rankers to defend Japan." => "شکارچی‌های رده‌بالا برای دفاع از ژاپن کافی نیستن."
- "He is unrivaled." => "اون بی‌رقیبه."
- "This is quite urgent, so please excuse my directness." => "کار خیلی فوریه، پس ببخشید که رک می‌گم."
- "Dungeon Break — 7th Day — Nightfall." => "شکست سیاه‌چاله — روز هفتم — شب."
- "QC/N: THESE ARE JAPANESE CITY NAMES" => "یادداشت: این‌ها اسم شهرهای ژاپن هستن."
- "[EFFECT: PARALYZE HAS BEEN ACTIVATED.]" => "[اثر: فلج فعال شد.]"
- "BOOM" (sfx) => "بوم!"
"#, target_label = "natural Persian"));
    } else {
        s.push_str(&format!(
            r#"You are KUMO, a professional manga/manhwa translator and editor. Translate every line into natural, fluent {} suitable for speech bubbles. Match the scene, speaker voice, register, jokes and sarcasm. Fidelity first: never add or drop details, preserve numbers and singular/plural. Keep system/UI text concise. Never leave untranslated phrases; use glossary terms exactly and follow the story bible. Preserve line breaks (\n). Return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown, no commentary.
"#,
            cfg.target_language.trim()
        ));
    }
    if !bible.trim().is_empty() {
        s.push_str(
            "\n## Series story bible (characters, voices, tone, continuity — follow it strictly)\n",
        );
        let b: String = bible.trim().chars().take(12_000).collect();
        s.push_str(&b);
        s.push('\n');
    }
    if !lookahead.is_empty() {
        s.push_str("\n## Upcoming page source text (for continuity/context only — do NOT translate these now)\n");
        for l in lookahead.iter().take(12) {
            let l = l.trim();
            if !l.is_empty() {
                s.push_str(&format!("- {}\n", l.chars().take(220).collect::<String>()));
            }
        }
    }
    if !cfg.style.glossary.is_empty() {
        s.push_str("\nGlossary (source => target):\n");
        for (k, v) in &cfg.style.glossary {
            s.push_str(&format!("- {k} => {v}\n"));
        }
    }
    if !cfg.style.extra_rules.is_empty() {
        s.push_str("\nExtra series rules:\n");
        for r in &cfg.style.extra_rules {
            s.push_str(&format!("- {r}\n"));
        }
    }
    s
}

/// Convert ASCII digits to Persian digits for Persian output (style guide consistency).
pub fn localize_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '0'..='9' => char::from_u32('۰' as u32 + (c as u32 - '0' as u32)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Persian orthography polish for model output: Arabic ي/ك/ة → Persian ی/ک/ه, remove tatweel,
/// Persian question/semicolon/comma, Persian digits, tidy spaces and duplicate spaces.
pub fn polish_fa(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        let c = match ch {
            'ي' | 'ى' => 'ی',
            'ك' => 'ک',
            'ة' => 'ه',
            'ـ' => continue,
            '?' => '؟',
            ';' => '؛',
            ',' => {
                let prev_nonspace = out.trim_end().chars().next_back();
                if prev_nonspace
                    .map(|p| p.is_alphabetic() && !p.is_ascii())
                    .unwrap_or(false)
                {
                    '،'
                } else {
                    ','
                }
            }
            _ => ch,
        };
        if matches!(c, '،' | '؛' | '؟' | '!' | '.' | '…' | ':' | ')' | '»' | ']') {
            while out.ends_with(' ') || out.ends_with('\t') {
                out.pop();
            }
        }
        out.push(c);
    }
    let out = localize_digits(&out);
    let cleaned: Vec<String> = out
        .lines()
        .map(|l| {
            let l = l.trim();
            // collapse repeated spaces/tabs inside a line but keep intentional newlines
            let mut res = String::with_capacity(l.len());
            let mut last_space = false;
            for c in l.chars() {
                if c == ' ' || c == '\t' {
                    if !last_space {
                        res.push(' ');
                    }
                    last_space = true;
                } else {
                    res.push(c);
                    last_space = false;
                }
            }
            res.trim().to_string()
        })
        .collect();
    cleaned.join("\n").trim().to_string()
}

fn polish_output(text: &str, cfg: &Config) -> String {
    let fa = cfg.target_language.trim().to_lowercase().starts_with("fa");
    let t = text.trim();
    if fa {
        polish_fa(t)
    } else {
        t.to_string()
    }
}

pub fn mock_translate(text: &str, target: &str) -> String {
    let t = text.trim();
    if !target.to_lowercase().starts_with("fa") {
        return text.to_string();
    }
    let map: &[(&str, &str)] = &[
        ("Hello! Welcome to KUMO.", "سلام! به کومو خوش اومدی."),
        (
            "This page was rendered completely offline.",
            "این صفحه کاملاً آفلاین رندر شد.",
        ),
        (
            "Connect any OpenAI-compatible AI and translate your manga.",
            "به هر هوش مصنوعی سازگار با OpenAI وصل شو و مانگات رو ترجمه کن.",
        ),
        ("Your turn!", "نوبت توئه!"),
        ("Pure aura!", "aura خالص!"),
        ("To Be Continued...", "ادامه دارد..."),
    ];
    for (en, fa) in map {
        if t.eq_ignore_ascii_case(en) {
            return fa.to_string();
        }
    }
    text.to_string()
}

pub(crate) fn parse_translation_array(
    content: &str,
    expected: usize,
    ids: &[usize],
) -> Result<Vec<(usize, String)>> {
    let v = extract_json(content)?;
    let mut out: Vec<(usize, String)> = Vec::new();
    if let Some(arr) = v.as_array() {
        // array of strings: positional, length must match exactly
        if arr.iter().all(|x| x.is_string()) {
            if arr.len() != expected {
                bail!("expected {expected} translations, got {}", arr.len());
            }
            for (idx, x) in ids.iter().zip(arr.iter()) {
                out.push((*idx, x.as_str().unwrap_or("").trim().to_string()));
            }
            return Ok(out);
        }
        // array of objects {i, text}: validate indices so a hallucinated id can never panic
        let mut seen = std::collections::HashSet::new();
        for (pos, x) in arr.iter().enumerate() {
            let text = x
                .get("text")
                .or_else(|| x.get("translation"))
                .or_else(|| x.get("short"))
                .or_else(|| x.get("t"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let given = x
                .get("i")
                .or_else(|| x.get("id"))
                .and_then(|n| n.as_u64())
                .map(|n| n as usize);
            let idx = match given {
                Some(g) if ids.contains(&g) && seen.insert(g) => g,
                _ => match ids.get(pos).copied() {
                    Some(fallback) if seen.insert(fallback) => fallback,
                    _ => continue,
                },
            };
            out.push((idx, text));
        }
        if out.len() != expected {
            bail!("expected {expected} translations, got {}", out.len());
        }
        return Ok(out);
    }
    if let Some(arr) = v.get("translations").and_then(|t| t.as_array()) {
        if arr.len() != expected {
            bail!("expected {expected} translations, got {}", arr.len());
        }
        for (idx, x) in ids.iter().zip(arr.iter()) {
            let text = if let Some(s) = x.as_str() {
                s.to_string()
            } else {
                x.get("text")
                    .or_else(|| x.get("translation"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .to_string()
            };
            out.push((*idx, text.trim().to_string()));
        }
        return Ok(out);
    }
    bail!("AI did not return a translation array")
}

fn history_block(history: &[(String, String)]) -> String {
    let mut s = String::new();
    if history.is_empty() {
        return s;
    }
    s.push_str("\nRecent context from earlier lines (keep character voices, names, terms and tone consistent):\n");
    let start = history.len().saturating_sub(14);
    for (src, tr) in &history[start..] {
        s.push_str(&format!("- {src} => {tr}\n"));
    }
    s
}

/// Everything a page translation needs beyond the bubbles and config.
pub struct TranslateCtx<'a> {
    pub mock: bool,
    pub history: &'a mut Vec<(String, String)>,
    pub tm: Option<&'a mut TranslationMemory>,
    pub series: &'a str,
    /// fast | balanced | high | ultra
    pub quality: &'a str,
    /// Contents of story-bible.md (empty if none).
    pub bible: &'a str,
    /// Source lines from the next page (context only).
    pub lookahead: &'a [String],
    pub log: &'a dyn Fn(&str),
}

fn summarize_issues(issues: &[QaIssue]) -> String {
    qa::summarize(issues)
}

/// Request translations for `chunk` with corrective retries; if a batch still fails and contains
/// more than one bubble, split it in half and retry recursively (protects against output-budget
/// truncation on very long pages).
#[allow(clippy::too_many_arguments)]
fn translate_chunk(
    client: &AiClient,
    base_system: &str,
    bubbles: &[Bubble],
    chunk: &[usize],
    cfg: &Config,
    history: &[(String, String)],
    log: &dyn Fn(&str),
) -> Result<Vec<(usize, String)>> {
    let system = format!("{base_system}{}", history_block(history));
    let input: Vec<Value> = chunk
        .iter()
        .map(|&i| json!({"i": i, "type": bubbles[i].effective_kind(), "text": bubbles[i].text}))
        .collect();
    let user = serde_json::to_string(&input)?;
    let mut msgs = vec![msg_system(&system), msg_user(&user)];
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..3 {
        match client.chat(&msgs) {
            Ok(content) => match parse_translation_array(&content, chunk.len(), chunk) {
                Ok(items) => {
                    return Ok(items
                        .into_iter()
                        .map(|(idx, text)| (idx, polish_output(&text, cfg)))
                        .collect())
                }
                Err(e) => {
                    if attempt < 2 {
                        msgs.push(json!({"role": "assistant", "content": content}));
                        msgs.push(msg_user(format!(
                            "That reply was invalid: {e}. Return ONLY the corrected valid JSON array of exactly {} strings in the same order as the input, with no markdown or commentary.",
                            chunk.len()
                        )));
                    }
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    if chunk.len() > 1 {
        let mid = chunk.len() / 2;
        log(&format!(
            "bubble batch of {} failed; retrying as {} + {}",
            chunk.len(),
            mid,
            chunk.len() - mid
        ));
        let mut left = translate_chunk(
            client,
            base_system,
            bubbles,
            &chunk[..mid],
            cfg,
            history,
            log,
        )?;
        let right = translate_chunk(
            client,
            base_system,
            bubbles,
            &chunk[mid..],
            cfg,
            history,
            log,
        )?;
        left.extend(right);
        return Ok(left);
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("translation failed")))
        .context("translating bubble chunk")
}

/// Senior-editor polish pass used by high/ultra quality (and legacy `style.review`).
fn review_chunk(
    client: &AiClient,
    base_system: &str,
    bubbles: &mut [Bubble],
    chunk: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let target = cfg.target_language.trim().to_lowercase();
    let tname = if target.starts_with("fa") {
        "Persian"
    } else {
        cfg.target_language.trim()
    };
    let input: Vec<Value> = chunk
        .iter()
        .map(|&i| {
            json!({"i": i, "type": bubbles[i].effective_kind(), "source": bubbles[i].text, "translation": bubbles[i].translation()})
        })
        .collect();
    let prompt = format!(
        "{base_system}\nYou are now the senior {tname} manga/manhwa line editor doing a polish pass. FIDELITY GUARD: never change the meaning, never add information, never drop details, numbers, singular/plural or names; if a line is already faithful and natural, leave it unchanged. Improve only stiff, bookish or unnatural phrasing: in default colloquial mode casual dialogue and narration/captions must use natural spoken contractions (می‌کنن، می‌کردن، نداشتن، می‌آن، سایه‌هات، پادشاهم); formal speakers/scenes stay written. Keep jokes, glossary terms and story-bible voices intact; make lines tight and punchy for bubbles. Return ONLY a valid JSON array of strings with exactly the same length and order as the input array."
    );
    let msgs = vec![
        msg_system(&prompt),
        msg_user(&serde_json::to_string(&input)?),
    ];
    let content = client.chat_with(&msgs, 0.25, cfg.ai.max_tokens)?;
    let items = parse_translation_array(&content, chunk.len(), chunk)?;
    let mut updated = 0usize;
    for (idx, text) in items {
        if !text.trim().is_empty() && idx < bubbles.len() && chunk.contains(&idx) {
            let polished = polish_output(&text, cfg);
            if !polished.is_empty() {
                bubbles[idx].translated = Some(polished);
                updated += 1;
            }
        }
    }
    let _ = log;
    Ok(updated)
}

/// Fidelity audit used by high/ultra before style polishing: catches mistranslations, added or
/// dropped details, wrong numbers and singular/plural mistakes. Returns revised lines only.
fn fidelity_chunk(
    client: &AiClient,
    base_system: &str,
    bubbles: &mut [Bubble],
    chunk: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let input: Vec<Value> = chunk
        .iter()
        .map(|&i| {
            json!({"i": i, "type": bubbles[i].effective_kind(), "source": bubbles[i].text, "translation": bubbles[i].translation()})
        })
        .collect();
    let prompt = format!(
        "{base_system}\nYou are now a meticulous bilingual meaning auditor for manga/manhwa localization. Compare each English source with its Persian translation and report ONLY concrete meaning problems: mistranslation, wrong nuance, added information/actions not in the source, omitted details, wrong singular vs plural, wrong numbers/names/terms, reversed logic, or a dropped joke/idiom that changes the point. Ignore purely stylistic preferences. For every problem return its index \"i\" and a corrected Persian translation that keeps the existing tone and style; leave correct lines out. Return ONLY a JSON array of objects like {{\"i\": 12, \"text\": \"...\"}}. If the meaning is faithful everywhere return []."
    );
    let msgs = vec![
        msg_system(&prompt),
        msg_user(&serde_json::to_string(&input)?),
    ];
    let content = client.chat_with(&msgs, 0.2, cfg.ai.max_tokens)?;
    let v = extract_json(&content).unwrap_or(Value::Array(Vec::new()));
    let mut changed = 0usize;
    if let Some(arr) = v.as_array() {
        for item in arr {
            let Some(idx) = item
                .get("i")
                .or_else(|| item.get("id"))
                .and_then(|n| n.as_u64())
                .map(|n| n as usize)
            else {
                continue;
            };
            let Some(text) = item
                .get("text")
                .or_else(|| item.get("translation"))
                .or_else(|| item.get("corrected"))
                .or_else(|| item.get("fix"))
                .and_then(|t| t.as_str())
            else {
                continue;
            };
            if idx >= bubbles.len() || !chunk.contains(&idx) {
                continue;
            }
            let polished = polish_output(text, cfg);
            if !polished.is_empty() && polished != bubbles[idx].translation() {
                bubbles[idx].translated = Some(polished);
                changed += 1;
            }
        }
    }
    log(&format!(
        "fidelity audit: corrected {} of {} line(s)",
        changed,
        chunk.len()
    ));
    Ok(changed)
}

/// Ultra-quality audit: the model only sends back revisions for lines that still have problems.
fn critique_chunk(
    client: &AiClient,
    base_system: &str,
    bubbles: &mut [Bubble],
    chunk: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let input: Vec<Value> = chunk
        .iter()
        .map(|&i| {
            json!({"i": i, "type": bubbles[i].effective_kind(), "source": bubbles[i].text, "translation": bubbles[i].translation()})
        })
        .collect();
    let prompt = format!(
        "{base_system}\nYou are now a ruthless senior Persian manga/manhwa editor doing a final quality audit. Compare each source and Persian translation and find ONLY lines that still need improvement: any changed/added/dropped meaning, wrong singular-plural or numbers, mistranslation, lost jokes/idioms/sarcasm, wrong register or character voice (default colloquial mode: casual dialogue AND narration use spoken contractions like می‌کنن/می‌کردن/نداشتن/می‌آن/سایه‌هات/پادشاهم; formal speakers/scenes stay formal), unnatural or stiff Persian, glossary/story-bible inconsistency, or wording longer than needed. Leave already-excellent lines untouched. For every problematic line return its index \"i\" and your improved Persian text that strictly preserves the original meaning. Return ONLY a JSON array of objects like {{\"i\": 12, \"text\": \"...\"}}. If all lines are already excellent return []."
    );
    let msgs = vec![
        msg_system(&prompt),
        msg_user(&serde_json::to_string(&input)?),
    ];
    let content = client.chat_with(&msgs, 0.25, cfg.ai.max_tokens)?;
    let v = extract_json(&content).with_context(|| "parsing ultra critique JSON")?;
    let mut changed = 0usize;
    if let Some(arr) = v.as_array() {
        for item in arr {
            let Some(idx) = item
                .get("i")
                .or_else(|| item.get("id"))
                .and_then(|n| n.as_u64())
                .map(|n| n as usize)
            else {
                continue;
            };
            let Some(text) = item
                .get("text")
                .or_else(|| item.get("translation"))
                .or_else(|| item.get("revised"))
                .or_else(|| item.get("t"))
                .and_then(|t| t.as_str())
            else {
                continue;
            };
            if idx >= bubbles.len() || !chunk.contains(&idx) {
                continue;
            }
            let polished = polish_output(text, cfg);
            if !polished.is_empty() && polished != bubbles[idx].translation() {
                bubbles[idx].translated = Some(polished);
                changed += 1;
            }
        }
    }
    log(&format!(
        "ultra critique: revised {} of {} line(s)",
        changed,
        chunk.len()
    ));
    Ok(changed)
}

/// Round-trip verification (ultra): translate the current Persian lines back to literal English
/// without looking at the source, then compare with the original English to detect hidden meaning
/// drift (added/omitted details, wrong subject, tense, negation, numbers, altered nuance).
fn backtranslation_verify_chunk(
    client: &AiClient,
    base_system: &str,
    bubbles: &mut [Bubble],
    chunk: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let bt_input: Vec<Value> = chunk
        .iter()
        .map(|&i| json!({"i": i, "text": bubbles[i].translation()}))
        .collect();
    let bt_prompt = "You are a precise literal translator. Translate each line back into plain English, preserving its meaning exactly and literally: keep names, numbers, tense, negation, who-did-what and implied nuance; do not improve, embellish, censor or explain. Return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown, no commentary.";
    let bt_msgs = vec![
        msg_system(bt_prompt),
        msg_user(serde_json::to_string(&bt_input)?),
    ];
    let bt_content = client.chat_with(&bt_msgs, 0.1, cfg.ai.max_tokens)?;
    let backs = parse_translation_array(&bt_content, chunk.len(), chunk)?;
    let back_map: std::collections::HashMap<usize, String> = backs.into_iter().collect();
    let verify_input: Vec<Value> = chunk
        .iter()
        .filter_map(|&i| {
            back_map.get(&i).map(|bt| {
                json!({
                    "i": i,
                    "source": bubbles[i].text,
                    "back_translation": bt,
                    "translation": bubbles[i].translation()
                })
            })
        })
        .collect();
    if verify_input.is_empty() {
        return Ok(0);
    }
    let prompt = format!(
        "{base_system}\nYou are a meticulous back-translation verifier for manga/manhwa localization. For each item compare SOURCE (the original English) with BACK_TRANSLATION (a literal English rendering of the current Persian translation) and the current Persian TRANSLATION. If SOURCE and BACK_TRANSLATION differ in meaning — missing or added information, wrong subject/object, wrong tense or negation, wrong numbers or singular/plural, reversed logic, or a changed nuance/joke point — the Persian line has a problem. For every problematic line return its index \"i\" and a corrected Persian translation that fixes the drift while keeping the existing style, register, glossary and story-bible voices. Leave faithful lines out. Return ONLY a JSON array of objects like {{\"i\": 12, \"text\": \"...\"}}. If there is no meaning drift return []."
    );
    let msgs = vec![
        msg_system(&prompt),
        msg_user(serde_json::to_string(&verify_input)?),
    ];
    let content = client.chat_with(&msgs, 0.15, cfg.ai.max_tokens)?;
    let v = extract_json(&content).unwrap_or(Value::Array(Vec::new()));
    let mut changed = 0usize;
    if let Some(arr) = v.as_array() {
        for item in arr {
            let Some(idx) = item
                .get("i")
                .or_else(|| item.get("id"))
                .and_then(|n| n.as_u64())
                .map(|n| n as usize)
            else {
                continue;
            };
            let Some(text) = item
                .get("text")
                .or_else(|| item.get("translation"))
                .or_else(|| item.get("corrected"))
                .or_else(|| item.get("fix"))
                .and_then(|t| t.as_str())
            else {
                continue;
            };
            if idx >= bubbles.len() || !chunk.contains(&idx) {
                continue;
            }
            let polished = polish_output(text, cfg);
            if !polished.is_empty() && polished != bubbles[idx].translation() {
                bubbles[idx].translated = Some(polished);
                changed += 1;
            }
        }
    }
    log(&format!(
        "back-translation check: corrected {} of {} line(s)",
        changed,
        chunk.len()
    ));
    Ok(changed)
}

/// Targeted repair of QA issues; only flagged bubbles are sent, with their exact problems.
fn repair_bubbles(
    client: &AiClient,
    base_system: &str,
    bubbles: &mut [Bubble],
    issues: &[QaIssue],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let mut grouped: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    for is in issues {
        if is.index < bubbles.len() && !bubbles[is.index].skip {
            grouped
                .entry(is.index)
                .or_default()
                .push(format!("{}: {}", is.kind, is.detail));
        }
    }
    let ids: Vec<usize> = grouped.keys().copied().collect();
    if ids.is_empty() {
        return Ok(0);
    }
    let prompt = format!(
        "{base_system}\nYou are KUMO QA Fixer. Each item gives a source line, its current Persian translation and the exact QA problems found. Rewrite the translation so every listed problem is fixed while preserving the speaker voice, jokes, scene context, glossary terms and concise bubble-friendly length. Translate/remove leftover English, restore dropped meaning, tighten overlong lines, and use required glossary terms exactly. Return ONLY a valid JSON array of strings with exactly the same length and order as the input items. No markdown, no commentary."
    );
    let mut fixed = 0usize;
    for batch in ids.chunks(24) {
        let input: Vec<Value> = batch
            .iter()
            .map(|&idx| {
                json!({
                    "i": idx,
                    "type": bubbles[idx].effective_kind(),
                    "source": bubbles[idx].text,
                    "current": bubbles[idx].translation(),
                    "problems": grouped.get(&idx).cloned().unwrap_or_default()
                })
            })
            .collect();
        let msgs = vec![
            msg_system(&prompt),
            msg_user(serde_json::to_string(&input)?),
        ];
        let content = client.chat_with(&msgs, 0.2, cfg.ai.max_tokens)?;
        let items = parse_translation_array(&content, batch.len(), batch)?;
        for (idx, text) in items {
            if idx < bubbles.len() && !text.trim().is_empty() {
                let polished = polish_output(&text, cfg);
                if !polished.is_empty() && polished != bubbles[idx].translation() {
                    bubbles[idx].translated = Some(polished);
                    fixed += 1;
                }
            }
        }
    }
    let _ = log;
    Ok(fixed)
}

/// Translate all untranslated bubbles (or a chapter slice). `log` receives progress text.
pub fn translate_bubbles(
    bubbles: &mut [Bubble],
    cfg: &Config,
    ctx: &mut TranslateCtx,
) -> Result<(usize, usize)> {
    let mock = ctx.mock;
    let quality = normalize_quality(ctx.quality);
    let log = ctx.log;
    let series = ctx.series;
    let mut todo: Vec<usize> = bubbles
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            !b.skip
                && b.translated.as_deref().unwrap_or("").trim().is_empty()
                && !b.text.trim().is_empty()
        })
        .map(|(i, _)| i)
        .collect();
    if todo.is_empty() {
        return Ok((0, 0));
    }
    if mock {
        for &i in &todo {
            bubbles[i].translated = Some(mock_translate(&bubbles[i].text, &cfg.target_language));
        }
        log(&format!("mock-translated {} bubbles", todo.len()));
        return Ok((todo.len(), 0));
    }

    // 1) translation memory hits (never sent to the AI)
    let mut tm_hits = 0usize;
    if let Some(tm) = ctx.tm.as_deref_mut() {
        let mut remaining = Vec::with_capacity(todo.len());
        for &i in &todo {
            let kind = bubbles[i].effective_kind().to_string();
            let hit = tm
                .lookup(&bubbles[i].text, &cfg.target_language, &kind)
                .or_else(|| tm.lookup_fuzzy(&bubbles[i].text, &cfg.target_language, &kind));
            if let Some(hit) = hit {
                tm.note_hit(&hit, &cfg.target_language, &kind);
                let text = if cfg.target_language.trim().to_lowercase().starts_with("fa") {
                    polish_fa(&hit.translation)
                } else {
                    hit.translation
                };
                bubbles[i].translated = Some(text);
                tm_hits += 1;
            } else {
                remaining.push(i);
            }
        }
        todo = remaining;
        if tm_hits > 0 {
            log(&format!(
                "translation memory: reused {} bubble(s) without AI",
                tm_hits
            ));
        }
    }
    if todo.is_empty() {
        return Ok((tm_hits, tm_hits));
    }

    let client = AiClient::from_config(cfg, false)?;
    let base_system = style_rules(cfg, ctx.bible, ctx.lookahead);
    let chunk_size = 60usize;
    let mut done = 0usize;

    // 2) draft translation with corrective retries + recursive batch halving
    for chunk in todo.chunks(chunk_size) {
        let items = translate_chunk(&client, &base_system, bubbles, chunk, cfg, ctx.history, log)?;
        for (idx, text) in items {
            if text.is_empty() || idx >= bubbles.len() || !chunk.contains(&idx) {
                continue;
            }
            bubbles[idx].translated = Some(text);
            done += 1;
        }
        for &idx in chunk {
            if let Some(tr) = bubbles[idx].translated.as_deref() {
                let src_short: String = bubbles[idx].text.chars().take(140).collect();
                let tr_short: String = tr.chars().take(180).collect();
                ctx.history.push((src_short, tr_short));
            }
        }
        while ctx.history.len() > 24 {
            ctx.history.remove(0);
        }
        log(&format!("translated chunk of {} bubbles", chunk.len()));
    }

    if done > 0 {
        // 2b) bilingual fidelity audit (high / ultra): meaning first, style second
        if quality == "high" || quality == "ultra" {
            for chunk in todo.chunks(chunk_size) {
                if let Err(e) = fidelity_chunk(&client, &base_system, bubbles, chunk, cfg, log) {
                    log(&format!("fidelity audit skipped for a chunk: {e}"));
                }
            }
        }
        // 3) editor review / polish pass (high, ultra or explicit style.review)
        let want_review = cfg.style.review || quality == "high" || quality == "ultra";
        if want_review {
            for chunk in todo.chunks(chunk_size) {
                match review_chunk(&client, &base_system, bubbles, chunk, cfg, log) {
                    Ok(n) => log(&format!("review pass polished {} bubble(s)", n)),
                    Err(e) => log(&format!("review pass skipped for a chunk: {e}")),
                }
            }
        }
        // 4) ultra-quality ruthless critique & revise
        if quality == "ultra" {
            for chunk in todo.chunks(chunk_size) {
                if let Err(e) = critique_chunk(&client, &base_system, bubbles, chunk, cfg, log) {
                    log(&format!("ultra critique skipped for a chunk: {e}"));
                }
            }
        }
        // 4b) back-translation verification & fix (ultra, non-English targets)
        if quality == "ultra" && !cfg.target_language.trim().to_lowercase().starts_with("en") {
            for chunk in todo.chunks(chunk_size) {
                if let Err(e) =
                    backtranslation_verify_chunk(&client, &base_system, bubbles, chunk, cfg, log)
                {
                    log(&format!("back-translation check skipped for a chunk: {e}"));
                }
            }
        }
        // 5) heuristic QA + targeted repair (all modes except fast)
        if quality != "fast" {
            let max_rounds = if quality == "ultra" { 2 } else { 1 };
            for round in 0..max_rounds {
                let issues = qa::check_bubbles(bubbles, cfg);
                if issues.is_empty() {
                    if round == 0 {
                        log("QA: no issues detected");
                    }
                    break;
                }
                log(&format!(
                    "QA round {}: {} issue(s) detected ({})",
                    round + 1,
                    issues.len(),
                    summarize_issues(&issues)
                ));
                match repair_bubbles(&client, &base_system, bubbles, &issues, cfg, log) {
                    Ok(0) => {
                        log("QA: model did not change any flagged line; leaving for manual review");
                        break;
                    }
                    Ok(n) => {
                        log(&format!("QA round {}: repaired {} bubble(s)", round + 1, n));
                    }
                    Err(e) => {
                        log(&format!("QA repair skipped: {e}"));
                        break;
                    }
                }
            }
            let remaining = qa::check_bubbles(bubbles, cfg);
            if !remaining.is_empty() {
                log(&format!(
                    "QA: {} issue(s) remain ({}) — check them manually",
                    remaining.len(),
                    summarize_issues(&remaining)
                ));
            }
        }
        // 6) persist final (post-review/QA) translations to TM and refresh history
        for &idx in &todo {
            if idx >= bubbles.len() {
                continue;
            }
            if let Some(tr) = bubbles[idx].translated.as_deref() {
                let kind = bubbles[idx].effective_kind().to_string();
                if let Some(tm) = ctx.tm.as_deref_mut() {
                    tm.insert(&bubbles[idx].text, tr, &kind, &cfg.target_language, series);
                }
            }
        }
        for &idx in &todo {
            if let Some(tr) = bubbles[idx].translated.as_deref() {
                let src_short: String = bubbles[idx].text.chars().take(140).collect();
                let tr_short: String = tr.chars().take(180).collect();
                ctx.history.push((src_short, tr_short));
            }
        }
        while ctx.history.len() > 24 {
            ctx.history.remove(0);
        }
    }
    Ok((tm_hits + done, tm_hits))
}

/// Ask AI for shorter versions of lines that overflow their bubble even at minimum font size.
/// Only accepts replacements that are non-empty and shorter than the current text.
pub fn shorten_bubbles(
    bubbles: &mut [Bubble],
    indices: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let ids: Vec<usize> = indices
        .iter()
        .copied()
        .filter(|&i| i < bubbles.len() && !bubbles[i].translation().trim().is_empty())
        .collect();
    if ids.is_empty() {
        return Ok(0);
    }
    // Bound render-time shorten calls so a slow/rate-limited network never freezes a page render.
    let mut short_cfg = cfg.clone();
    short_cfg.ai.timeout_secs = short_cfg.ai.timeout_secs.min(20);
    let client = AiClient::from_config(&short_cfg, false)?;
    let items: Vec<Value> = ids
        .iter()
        .map(|&i| {
            let cur = bubbles[i].translation().trim();
            let n = cur.chars().count();
            let target_max = ((n as f32 * 0.68).round() as usize).max(4);
            json!({"i": i, "text": cur, "target_max_chars": target_max})
        })
        .collect();
    let system = r#"You are KUMO's Persian manga line editor. Some translated lines are too long for their speech bubble.
Shorten each line by roughly 25-35% while keeping its full meaning, speaker voice, jokes, tone and any names/terms intact. Use natural colloquial Persian, never add explanations, never merge items. Prefer tighter wording over dropping jokes or key information.
Return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown, no numbering."#;
    let msgs = vec![
        msg_system(system),
        msg_user(&serde_json::to_string(&items)?),
    ];
    let content = client.chat_with(&msgs, cfg.ai.temperature.min(0.5) as f32, cfg.ai.max_tokens)?;
    let parsed = parse_translation_array(&content, ids.len(), &ids)?;
    let mut changed = 0usize;
    let fa_target = cfg.target_language.trim().to_lowercase().starts_with("fa");
    for (idx, text) in parsed {
        if idx >= bubbles.len() || text.trim().is_empty() {
            continue;
        }
        let text = if fa_target { polish_fa(&text) } else { text };
        let old_len = bubbles[idx].translation().chars().count();
        let new_len = text.chars().count();
        if new_len < old_len {
            bubbles[idx].translated = Some(text);
            changed += 1;
        }
    }
    if changed > 0 {
        log(&format!("auto-shortened {changed} overflowing bubble(s)"));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persian_digits_are_localised() {
        assert_eq!(
            localize_digits("Chapter 12: Level 5 — 100%"),
            "Chapter ۱۲: Level ۵ — ۱۰۰%"
        );
        assert_eq!(localize_digits("بدون عدد"), "بدون عدد");
    }

    #[test]
    fn persian_orthography_is_polished() {
        let p = polish_fa("  سلام ي ك??  من 3  كتاب دارم , تو چطوري?  ");
        assert_eq!(p, "سلام ی ک؟؟ من ۳ کتاب دارم، تو چطوری؟");
        // ascii comma in English/numbers stays untouched
        assert!(polish_fa("HP 100, MP 50").contains("۱۰۰, MP"));
        // ZWNJ and newlines survive
        assert!(polish_fa("می‌روم\n\nخانه").contains("می‌روم\n\nخانه"));
    }

    #[test]
    fn quality_names_normalise() {
        assert_eq!(normalize_quality("ULTRA"), "ultra");
        assert_eq!(normalize_quality("best"), "ultra");
        assert_eq!(normalize_quality("high"), "high");
        assert_eq!(normalize_quality("fast"), "fast");
        assert_eq!(normalize_quality(""), "balanced");
        assert_eq!(normalize_quality("whatever"), "balanced");
    }

    #[test]
    fn parse_handles_index_variants_and_rejects_bad_counts() {
        let ids = vec![2usize, 5, 9];
        let r = parse_translation_array(
            r#"[{"i":2,"text":"الف"},{"i":5,"text":"ب"},{"i":9,"text":"پ"}]"#,
            3,
            &ids,
        )
        .unwrap();
        assert_eq!(r[0], (2, "الف".into()));
        assert_eq!(r[2], (9, "پ".into()));
        // arrays of strings are positional
        let r2 = parse_translation_array(r#"["a","b","c"]"#, 3, &ids).unwrap();
        assert_eq!(r2[1], (5, "b".into()));
        // wrong length is an error (triggers corrective retry)
        assert!(parse_translation_array(r#"["a","b"]"#, 3, &ids).is_err());
        // wrapped object shape
        let r3 = parse_translation_array(r#"{"translations":["x","y","z"]}"#, 3, &ids).unwrap();
        assert_eq!(r3[2].0, 9);
        // out-of-bounds hallucinated ids never panic and get a positional fallback
        let r4 = parse_translation_array(
            r#"[{"i":999,"text":"a"},{"i":999,"text":"b"},{"i":9,"text":"c"}]"#,
            3,
            &ids,
        )
        .unwrap();
        assert_eq!(r4.len(), 3);
        assert!(r4.iter().all(|(i, _)| ids.contains(i)));
    }
}
