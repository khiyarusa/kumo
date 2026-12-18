//! Heuristic translation QA: finds likely untranslated lines, missing glossary terms,
//! overlong/too-short bubbles, accidental duplicates and leftover English before release.
//! Issues are sent back to the model for targeted repair (when quality mode allows it).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::config::Config;
use crate::model::Bubble;
use crate::util::collapse_ws;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QaIssue {
    /// Index into the bubble slice (or paragraph list) the issue refers to.
    pub index: usize,
    /// untranslated | glossary_missing | too_long | too_short | duplicate | retained_english
    pub kind: String,
    pub detail: String,
}

fn persian_chars(s: &str) -> usize {
    s.chars()
        .filter(|c| ('\u{0600}'..='\u{06FF}').contains(c) && c.is_alphabetic())
        .count()
}

fn alpha_count(s: &str) -> usize {
    s.chars().filter(|c| c.is_alphabetic()).count()
}

fn latin_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| w.len() >= 4)
        .map(|w| w.to_lowercase())
        .collect()
}

fn norm_compare(s: &str) -> String {
    collapse_ws(s)
        .to_lowercase()
        .replace(['\u{200c}', '\u{200f}', '\u{200e}'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '.' | '!'
                        | '?'
                        | '؟'
                        | '…'
                        | '،'
                        | ','
                        | '؛'
                        | ';'
                        | ':'
                        | '"'
                        | '\''
                        | '«'
                        | '»'
                        | '“'
                        | '”'
                )
        })
        .to_string()
}

/// Compact form-insensitive text for glossary matching (ZWNJ/space variants collapse).
fn loose(s: &str) -> String {
    collapse_ws(&s.replace('\u{200c}', " ")).to_lowercase()
}

/// Case-insensitive check that `term` appears in `hay`; ASCII edges respect word boundaries so
/// "guard" does not match "guardian".
fn contains_source_term(hay: &str, term: &str) -> bool {
    let h = hay.to_lowercase();
    let t = collapse_ws(term.trim()).to_lowercase();
    if t.is_empty() {
        return false;
    }
    let mut from = 0usize;
    while let Some(rel) = h[from..].find(&t) {
        let a = from + rel;
        let b = a + t.len();
        let before_ok = !t
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
            || h[..a]
                .chars()
                .next_back()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
        let after_ok = !t
            .chars()
            .next_back()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
            || h[b..]
                .chars()
                .next()
                .map(|c| !c.is_ascii_alphanumeric())
                .unwrap_or(true);
        if before_ok && after_ok {
            return true;
        }
        from = b.max(from + 1).min(h.len());
        if !h.is_char_boundary(from) {
            break;
        }
    }
    false
}

/// Convert Persian/Arabic-Indic digits to ASCII for numeric comparisons.
fn ascii_digits(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '۰'..='۹' => char::from_u32('0' as u32 + (c as u32 - '۰' as u32)).unwrap_or(c),
            '٠'..='٩' => char::from_u32('0' as u32 + (c as u32 - '٠' as u32)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Extract digit runs (e.g. "31", "172", "174").
fn numbers_in(s: &str) -> Vec<String> {
    let ascii = ascii_digits(s);
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in ascii.chars() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Run QA checks over bubble translations. `check_duplicates` should be false for prose where
/// repeated short sentences are natural.
pub fn check_bubbles_with(
    bubbles: &[Bubble],
    cfg: &Config,
    check_duplicates: bool,
) -> Vec<QaIssue> {
    let fa = cfg.target_language.trim().to_lowercase().starts_with("fa");
    let mut issues: Vec<QaIssue> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (i, b) in bubbles.iter().enumerate() {
        if b.skip {
            continue;
        }
        let src = b.text.trim();
        if src.is_empty() {
            continue;
        }
        let tr = b.translation().trim();
        if tr.is_empty() {
            issues.push(QaIssue {
                index: i,
                kind: "untranslated".into(),
                detail: "no translation was produced for this line".into(),
            });
            continue;
        }
        let kind = b.effective_kind();
        let src_alpha = alpha_count(src);
        let src_norm = norm_compare(src);
        let tr_norm = norm_compare(tr);
        let only_symbols = src_alpha == 0;
        // 1) unchanged source text / no target-script output
        if !only_symbols && !src_norm.is_empty() && src_norm == tr_norm {
            issues.push(QaIssue {
                index: i,
                kind: "untranslated".into(),
                detail: format!(
                    "translation is identical to the source (\"{}\")",
                    src.chars().take(40).collect::<String>()
                ),
            });
        } else if fa && src_alpha >= 2 && persian_chars(tr) == 0 {
            issues.push(QaIssue {
                index: i,
                kind: "untranslated".into(),
                detail: format!(
                    "output has no Persian text: \"{}\"",
                    tr.chars().take(50).collect::<String>()
                ),
            });
        }
        if fa {
            // 2) required glossary terms
            let tr_loose = loose(tr);
            for (g_src, g_dst) in &cfg.style.glossary {
                if g_src.trim().chars().count() < 2 || g_dst.trim().is_empty() {
                    continue;
                }
                if contains_source_term(src, g_src) && !tr_loose.contains(&loose(g_dst)) {
                    issues.push(QaIssue {
                        index: i,
                        kind: "glossary_missing".into(),
                        detail: format!(
                            "use «{}» for the glossary term «{}»",
                            g_dst.trim(),
                            g_src.trim()
                        ),
                    });
                }
            }
            // 2b) numbers from the source must survive in the translation (digits or Persian digits)
            if kind != "sfx" {
                let src_nums = numbers_in(src);
                if !src_nums.is_empty() {
                    let tr_nums = numbers_in(tr);
                    let mut missing: Vec<String> = src_nums
                        .into_iter()
                        .filter(|n| !tr_nums.iter().any(|t| t == n))
                        .collect();
                    missing.sort();
                    missing.dedup();
                    if !missing.is_empty() {
                        issues.push(QaIssue {
                            index: i,
                            kind: "numbers_missing".into(),
                            detail: format!(
                                "preserve the number(s) {} from the source (use Persian digits)",
                                missing.join("، ")
                            ),
                        });
                    }
                }
            }
            // 3) leftover English
            if kind != "system" {
                let src_lw: Vec<String> = latin_words(src);
                let allowed = [
                    "hp", "mp", "exp", "sp", "str", "int", "agi", "luk", "boss", "dungeon", "aura",
                ];
                let retained: Vec<String> = latin_words(tr)
                    .into_iter()
                    .filter(|w| {
                        src_lw.iter().any(|s| s == w)
                            && !allowed.contains(&w.as_str())
                            && !cfg.style.glossary.iter().any(|(k, v)| {
                                k.to_lowercase().contains(w) || v.to_lowercase().contains(w)
                            })
                    })
                    .collect();
                let pc = persian_chars(tr);
                if retained.len() >= 3 || (!retained.is_empty() && pc < 6) {
                    let mut uniq: Vec<String> = retained.clone();
                    uniq.sort();
                    uniq.dedup();
                    issues.push(QaIssue {
                        index: i,
                        kind: "retained_english".into(),
                        detail: format!(
                            "untranslated English words remain ({}); translate them naturally into Persian",
                            uniq.join(", ")
                        ),
                    });
                }
            }
        }
        // 4) length sanity (skip SFX and short reactions)
        if kind != "sfx" {
            let sl = src.chars().filter(|c| !c.is_whitespace()).count();
            let tl = tr.chars().filter(|c| !c.is_whitespace()).count();
            if sl >= 14 {
                let ratio = tl as f32 / sl as f32;
                if ratio > 2.8 {
                    issues.push(QaIssue {
                        index: i,
                        kind: "too_long".into(),
                        detail: format!(
                            "translation is {:.1}× longer than the source ({} vs {} chars); tighten it so it fits the bubble",
                            ratio, tl, sl
                        ),
                    });
                } else if ratio < 0.32 && src_alpha >= 8 {
                    issues.push(QaIssue {
                        index: i,
                        kind: "too_short".into(),
                        detail: format!(
                            "translation seems to drop content ({:.2}× of source length); restore the full meaning",
                            ratio
                        ),
                    });
                }
            }
        }
        // 5) accidental duplicates of another source line (very short/common lines excluded)
        if check_duplicates && tr_norm.chars().count() >= 8 && alpha_count(tr) >= 4 {
            if let Some(&first) = seen.get(&tr_norm) {
                if norm_compare(&bubbles[first].text) != src_norm {
                    issues.push(QaIssue {
                        index: i,
                        kind: "duplicate".into(),
                        detail: "same translation was used for a different source line; write a distinct translation".into(),
                    });
                }
            } else {
                seen.insert(tr_norm, i);
            }
        }
    }
    issues
}

/// Run QA checks over bubble translations (with duplicate detection enabled).
pub fn check_bubbles(bubbles: &[Bubble], cfg: &Config) -> Vec<QaIssue> {
    check_bubbles_with(bubbles, cfg, true)
}

/// Short human summary of issue kinds, e.g. "untranslated×2, too_long×1".
pub fn summarize(issues: &[QaIssue]) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for i in issues {
        *counts.entry(i.kind.as_str()).or_insert(0) += 1;
    }
    let mut pairs: Vec<(&str, usize)> = counts.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    pairs
        .into_iter()
        .map(|(k, n)| format!("{k}×{n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bubble(src: &str, tr: &str, kind: &str) -> Bubble {
        Bubble {
            id: None,
            text: src.into(),
            kind: kind.into(),
            bbox: [0.0; 4],
            translated: Some(tr.into()),
            skip: false,
            rotation: 0.0,
        }
    }

    #[test]
    fn catches_missing_and_english_and_glossary() {
        let mut cfg = Config::default();
        cfg.style.glossary.insert("aura".into(), "اورا".into());
        let bubbles = vec![
            bubble(
                "Hello, how are you doing today?",
                "Hello, how are you doing today?",
                "speech",
            ),
            bubble(
                "The aura is overflowing!",
                "انرژی در حال فوران است!",
                "speech",
            ),
            bubble(
                "I will never forgive you for this betrayal!",
                "نه!",
                "speech",
            ),
        ];
        let issues = check_bubbles(&bubbles, &cfg);
        assert!(issues
            .iter()
            .any(|i| i.index == 0 && i.kind == "untranslated"));
        assert!(issues
            .iter()
            .any(|i| i.index == 1 && i.kind == "glossary_missing"));
        assert!(issues.iter().any(|i| i.index == 2 && i.kind == "too_short"));
    }

    #[test]
    fn accepts_clean_translations_and_detects_duplicates() {
        let mut cfg = Config::default();
        cfg.style
            .glossary
            .insert("Sung Jin-Woo".into(), "سونگ جین وو".into());
        let bubbles = vec![
            bubble("Sung Jin-Woo is here.", "سونگ جین وو اینجاست.", "speech"),
            bubble(
                "We should leave before the guards arrive.",
                "باید قبل از رسیدن نگهبان‌ها بریم.",
                "speech",
            ),
            bubble(
                "This is a completely different sentence about the weather.",
                "باید قبل از رسیدن نگهبان‌ها بریم.",
                "speech",
            ),
            bubble(
                "[EFFECT: PARALYZE HAS BEEN ACTIVATED.]",
                "[اثر: فلج فعال شد.]",
                "system",
            ),
            bubble("BOOM", "بوم!", "sfx"),
        ];
        let issues = check_bubbles(&bubbles, &cfg);
        assert!(
            issues.iter().all(|i| i.index == 2 && i.kind == "duplicate"),
            "unexpected issues: {issues:?}"
        );
        // ZWNJ variant of the glossary term is accepted
        let ok = vec![bubble(
            "Sung Jin-Woo is here.",
            "سونگ جین‌وو اینجاست.",
            "speech",
        )];
        assert!(check_bubbles(&ok, &cfg).is_empty());
    }

    #[test]
    fn catches_missing_numbers_but_accepts_persian_digits() {
        let cfg = Config::default();
        let bad = vec![bubble(
            "There are 31 giants attacking the city!",
            "غول‌ها دارن به شهر حمله می‌کنن!",
            "speech",
        )];
        let issues = check_bubbles(&bad, &cfg);
        assert!(
            issues
                .iter()
                .any(|i| i.kind == "numbers_missing" && i.detail.contains("31")),
            "{issues:?}"
        );
        let ok = vec![bubble(
            "There are 31 giants attacking the city!",
            "۳۱ غول دارن به شهر حمله می‌کنن!",
            "speech",
        )];
        assert!(check_bubbles(&ok, &cfg).is_empty());
    }
    #[test]
    fn glossary_source_matching_respects_word_boundaries() {
        let mut cfg = Config::default();
        cfg.style.glossary.insert("guard".into(), "گارد".into());
        let b = vec![bubble(
            "The guardian is watching us.",
            "نگهبان دارد ما را تماشا می‌کند.",
            "speech",
        )];
        assert!(check_bubbles(&b, &cfg).is_empty());
        let b2 = vec![bubble(
            "The guard is watching us.",
            "نگهبان دارد ما را تماشا می‌کند.",
            "speech",
        )];
        assert!(check_bubbles(&b2, &cfg)
            .iter()
            .any(|i| i.kind == "glossary_missing"));
    }
}
