//! Context-aware bubble translation using the configured OpenAI-compatible chat model.
//!
//! Features: scene-aware batches, history from earlier pages, per-series glossary and rules,
//! translation memory reuse, corrective retries, an optional review pass and an auto-shorten
//! pass for lines that overflow their bubble.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::model::Bubble;
use crate::tm::TranslationMemory;

fn style_rules(cfg: &Config) -> String {
    let target = cfg.target_language.trim().to_lowercase();
    let mut s = String::new();
    if target.starts_with("fa") {
        let formal = cfg.style.tone.trim().eq_ignore_ascii_case("formal");
        let tone_line = if formal {
            "Use polite, fluent written Persian (فارسی رسمی و ادبیِ روان) suitable for narration and formal scenes; keep dialogue natural, not archaic."
        } else {
            "Default to natural, fluent, colloquial Persian (فارسی محاوره‌ای، خودمونی و روان) for speech bubbles; narration and formal characters may be slightly more polished while staying readable."
        };
        s.push_str(&format!(r#"You are KUMO, a professional Persian manga/manhwa translator. Translate every English line into {target_label}.
Rules:
1. {tone_line}
2. Read the whole batch first to understand the scene. Match each speaker's voice and emotion (calm, panic, anger, mockery, teasing, sarcasm, formality); translate jokes, taunts and roasting so the Persian hits with the same effect — never word-for-word or stiff translationese.
3. Write like a top Persian scanlation: idiomatic, natural rhythm, no repeated awkward words, proper Persian punctuation (، ؟ ! …), ZWNJ where needed.
4. Insults/profanity: keep matching force with natural Persian slang (عوضی، آشغال، حرومزاده، لعنتی، گند بزنم...) — no censorship, no exaggeration.
5. System/UI/stat/quest messages: concise and clean; consistent terms (اعلان، لول‌آپ، کوئست، پاداش، مهارت، [اثر: ... فعال شد.]، سطح، خستگی، شغل، HP/MP). Use Persian digits for numbers, keep HP/MP and rank letters E/D/C/B/A/S Latin.
6. Keep spoken lines concise and bubble-friendly; do not add explanations. Shouts stay punchy; long lines should stay as short as natural Persian allows without losing meaning.
7. If type is "sfx", return a short natural Persian sound word (e.g. دینگ، غرش، سووش، بوم، تیک).
8. Preserve line breaks (\n) when present and never merge two bubbles.
9. Names, places, skills and terms in the glossary MUST be used exactly as given; never invent a different spelling for a glossary term.
10. Translate EVERY item and return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown fences, no numbering, no commentary.
"#, target_label = "natural Persian"));
    } else {
        s.push_str(&format!(r#"You are KUMO, a professional manga/manhwa translator. Translate every line into natural, fluent {} suitable for speech bubbles. Match the scene, speaker mood, jokes and sarcasm. Keep system/UI text concise. Preserve line breaks. Use glossary terms exactly. Translate EVERY item and return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown, no commentary.
"#, cfg.target_language.trim()));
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
    s.push_str("\nRecent context from earlier pages (keep character names, terms and tone consistent with these):\n");
    let start = history.len().saturating_sub(12);
    for (src, tr) in &history[start..] {
        s.push_str(&format!("- {src} => {tr}\n"));
    }
    s
}

/// Translate all untranslated bubbles (or a chapter slice). `log` receives progress text.
/// `tm` is an optional persistent translation memory: exact/fuzzy hits skip the AI call and new
/// translations are recorded for future chapters.
#[allow(clippy::too_many_arguments)]
pub fn translate_bubbles(
    bubbles: &mut [Bubble],
    cfg: &Config,
    mock: bool,
    log: &dyn Fn(&str),
    history: &mut Vec<(String, String)>,
    mut tm: Option<&mut TranslationMemory>,
    series: &str,
) -> Result<(usize, usize)> {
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
    if let Some(tm) = tm.as_deref_mut() {
        let mut remaining = Vec::with_capacity(todo.len());
        for &i in &todo {
            let kind = bubbles[i].effective_kind().to_string();
            let hit = tm
                .lookup(&bubbles[i].text, &cfg.target_language, &kind)
                .or_else(|| tm.lookup_fuzzy(&bubbles[i].text, &cfg.target_language, &kind));
            if let Some(hit) = hit {
                tm.note_hit(&hit, &cfg.target_language, &kind);
                bubbles[i].translated = Some(hit.translation);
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
    let base_system = style_rules(cfg);
    let chunk_size = 60usize;
    let mut done = 0usize;

    for chunk in todo.chunks(chunk_size) {
        let system = format!("{base_system}{}", history_block(history));
        let input: Vec<Value> = chunk
            .iter()
            .map(|&i| json!({"i": i, "type": bubbles[i].effective_kind(), "text": bubbles[i].text}))
            .collect();
        let user = serde_json::to_string(&input)?;
        let mut msgs = vec![msg_system(&system), msg_user(&user)];
        let mut ok = false;
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..3 {
            match client.chat(&msgs) {
                Ok(content) => match parse_translation_array(&content, chunk.len(), chunk) {
                    Ok(items) => {
                        let fa_target = cfg.target_language.trim().to_lowercase().starts_with("fa");
                        for (idx, raw_text) in items {
                            if raw_text.is_empty() || idx >= bubbles.len() || !chunk.contains(&idx)
                            {
                                continue;
                            }
                            let text = if fa_target {
                                localize_digits(&raw_text)
                            } else {
                                raw_text
                            };
                            let src_short: String = bubbles[idx].text.chars().take(140).collect();
                            let tr_short: String = text.chars().take(180).collect();
                            history.push((src_short, tr_short));
                            let kind = bubbles[idx].effective_kind().to_string();
                            if let Some(tm) = tm.as_deref_mut() {
                                tm.insert(
                                    &bubbles[idx].text.clone(),
                                    &text,
                                    &kind,
                                    &cfg.target_language,
                                    series,
                                );
                            }
                            bubbles[idx].translated = Some(text);
                            done += 1;
                        }
                        while history.len() > 24 {
                            history.remove(0);
                        }
                        ok = true;
                        break;
                    }
                    Err(e) => {
                        // corrective retry: show the model what was wrong with its previous reply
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
        if !ok {
            return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("translation failed")))
                .context("translating bubble chunk");
        }
        log(&format!("translated chunk of {} bubbles", chunk.len()));
    }

    // optional review pass: polish tone, consistency and naturalness
    if cfg.style.review && done > 0 {
        let target = cfg.target_language.trim().to_lowercase();
        let tname = if target.starts_with("fa") {
            "Persian"
        } else {
            cfg.target_language.trim()
        };
        for chunk in todo.chunks(chunk_size) {
            let input: Vec<Value> = chunk
                .iter()
                .map(|&i| {
                    json!({"i": i, "type": bubbles[i].effective_kind(), "source": bubbles[i].text, "translation": bubbles[i].translation()})
                })
                .collect();
            let prompt = format!(
                "{base_system}\nYou are now the senior {tname} line editor. Review and polish each translation: keep the meaning, speaker voice, jokes and glossary terms, fix any stiff, awkward or unnatural phrasing, and keep lines bubble-friendly. Do not add notes. Return ONLY a valid JSON array of strings with exactly the same length and order as the input array."
            );
            let msgs = vec![
                msg_system(&prompt),
                msg_user(&serde_json::to_string(&input)?),
            ];
            if let Ok(content) = client.chat(&msgs) {
                match parse_translation_array(&content, chunk.len(), chunk) {
                    Ok(items) => {
                        let fa_target = target.starts_with("fa");
                        for (idx, text) in items {
                            if !text.is_empty() && idx < bubbles.len() && chunk.contains(&idx) {
                                bubbles[idx].translated = Some(if fa_target {
                                    localize_digits(&text)
                                } else {
                                    text
                                });
                            }
                        }
                        log(&format!("reviewed {} bubble(s)", chunk.len()));
                    }
                    Err(e) => log(&format!("review pass skipped for a chunk: {e}")),
                }
            } else {
                log("review pass skipped for a chunk (AI error)");
            }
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
    let client = AiClient::from_config(cfg, false)?;
    let items: Vec<Value> = ids
        .iter()
        .map(|&i| {
            let cur = bubbles[i].translation().trim();
            let n = cur.chars().count();
            let target_max = ((n as f32 * 0.68).round() as usize).max(4);
            json!({"i": i, "text": cur, "target_max_chars": target_max})
        })
        .collect();
    let system = r#"You are KUMO's Persian line editor. Some translated lines are too long for their speech bubble.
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
        let text = if fa_target {
            localize_digits(&text)
        } else {
            text
        };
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
