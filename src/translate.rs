//! Context-aware bubble translation using the configured OpenAI-compatible chat model.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::model::Bubble;

fn style_rules(cfg: &Config) -> String {
    let target = cfg.target_language.trim().to_lowercase();
    let mut s = String::new();
    if target.starts_with("fa") {
        s.push_str(r#"You are KUMO, a professional Persian manga/manhwa translator. Translate every English line into natural, fluent, colloquial Persian (فارسی محاوره‌ای، خودمونی و روان) for speech bubbles.
Rules:
1. Read the whole batch first to understand the scene. Match each speaker's voice and emotion (calm, panic, anger, mockery, teasing, sarcasm, formality); translate jokes, taunts and roasting so the Persian hits with the same effect — never word-for-word or stiff translationese.
2. Write like a top Persian scanlation: idiomatic, natural rhythm, no repeated awkward words, proper Persian punctuation (، ؟ ! …), ZWNJ where needed.
3. Insults/profanity: keep matching force with natural Persian slang (عوضی، آشغال، حرومزاده، لعنتی، گند بزنم...) — no censorship, no exaggeration.
4. System/UI/stat/quest messages: concise and clean; consistent terms (اعلان، لول‌آپ، کوئست، پاداش، مهارت، [اثر: ... فعال شد.]، سطح، خستگی، شغل، HP/MP). Use Persian digits for numbers, keep HP/MP and rank letters E/D/C/B/A/S Latin.
5. Keep spoken lines concise and bubble-friendly; do not add explanations.
6. If type is "sfx", return a short natural Persian sound word (e.g. دینگ، غرش، سووش، بوم، تیک).
7. Preserve line breaks (\n) when present and never merge two bubbles.
8. Translate EVERY item and return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown fences, no numbering, no commentary.
"#);
    } else {
        s.push_str(&format!(r#"You are KUMO, a professional manga/manhwa translator. Translate every line into natural, fluent {} suitable for speech bubbles. Match the scene, speaker mood, jokes and sarcasm. Keep system/UI text concise. Preserve line breaks. Translate EVERY item and return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown, no commentary.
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

fn parse_translation_array(
    content: &str,
    expected: usize,
    ids: &[usize],
) -> Result<Vec<(usize, String)>> {
    let v = extract_json(content)?;
    let mut out = Vec::new();
    if let Some(arr) = v.as_array() {
        // array of strings
        if arr.iter().all(|x| x.is_string()) {
            if arr.len() != expected {
                bail!("expected {expected} translations, got {}", arr.len());
            }
            for (idx, x) in ids.iter().zip(arr.iter()) {
                out.push((*idx, x.as_str().unwrap_or("").trim().to_string()));
            }
            return Ok(out);
        }
        // array of objects {i/text}
        for (pos, x) in arr.iter().enumerate() {
            let text = x
                .get("text")
                .or_else(|| x.get("translation"))
                .or_else(|| x.get("t"))
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let idx = x
                .get("i")
                .or_else(|| x.get("id"))
                .and_then(|n| n.as_u64())
                .map(|n| n as usize)
                .unwrap_or_else(|| ids.get(pos).copied().unwrap_or(0));
            out.push((idx, text));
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

/// Translate all untranslated bubbles on a page (or a chapter slice). `log` receives progress text.
pub fn translate_bubbles(
    bubbles: &mut [Bubble],
    cfg: &Config,
    mock: bool,
    log: &dyn Fn(&str),
) -> Result<usize> {
    let todo: Vec<usize> = bubbles
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            !b.skip
                && b.translated.as_deref().unwrap_or("").trim().is_empty()
                && !b.text.trim().is_empty()
                && b.effective_kind() != "sfx"
        })
        .map(|(i, _)| i)
        .collect();
    if todo.is_empty() {
        return Ok(0);
    }
    if mock {
        for &i in &todo {
            bubbles[i].translated = Some(mock_translate(&bubbles[i].text, &cfg.target_language));
        }
        log(&format!("mock-translated {} bubbles", todo.len()));
        return Ok(todo.len());
    }
    let client = AiClient::from_config(cfg, false)?;
    let system = style_rules(cfg);
    let chunk_size = 60usize;
    let mut done = 0usize;
    for chunk in todo.chunks(chunk_size) {
        let input: Vec<Value> = chunk
            .iter()
            .map(|&i| json!({"i": i, "type": bubbles[i].effective_kind(), "text": bubbles[i].text}))
            .collect();
        let user = serde_json::to_string(&input)?;
        let mut ok = false;
        let mut last_err = None;
        for _attempt in 0..3 {
            let msgs = vec![msg_system(&system), msg_user(&user)];
            match client
                .chat(&msgs)
                .and_then(|c| parse_translation_array(&c, chunk.len(), chunk))
            {
                Ok(items) => {
                    for (idx, text) in items {
                        if !text.is_empty() {
                            bubbles[idx].translated = Some(text);
                            done += 1;
                        }
                    }
                    ok = true;
                    break;
                }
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
    // optional review pass
    if cfg.style.review && done > 0 {
        for chunk in todo.chunks(chunk_size) {
            let input: Vec<Value> = chunk.iter().map(|&i| json!({"i": i, "type": bubbles[i].effective_kind(), "source": bubbles[i].text, "translation": bubbles[i].translation()})).collect();
            let prompt = format!("{}\nReview and polish these Persian translations: keep meaning, tone and consistency, fix any awkward or unnatural phrasing, and return ONLY the same JSON array of strings in the same order.", system);
            let msgs = vec![
                msg_system(&prompt),
                msg_user(&serde_json::to_string(&input)?),
            ];
            if let Ok(content) = client.chat(&msgs) {
                if let Ok(items) = parse_translation_array(&content, chunk.len(), chunk) {
                    for (idx, text) in items {
                        if !text.is_empty() {
                            bubbles[idx].translated = Some(text);
                        }
                    }
                }
            }
        }
    }
    Ok(done)
}
