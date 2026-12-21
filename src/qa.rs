//! Heuristic translation QA: finds likely untranslated lines, missing glossary terms,
//! overlong/too-short bubbles, accidental duplicates and leftover English before release.
//! Issues are sent back to the model for targeted repair (when quality mode allows it).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::glossary::GlossaryFile;
use crate::model::{parse_annotations, Bubble};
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

/// Compact form-insensitive text for glossary matching (ZWNJ/space variants collapse and
/// optional Arabic diacritics/tatweel are ignored so «اِلی» matches «الی»).
fn loose(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| {
            !(('\u{064B}'..='\u{0652}').contains(c) || *c == '\u{0670}' || *c == '\u{0640}')
        })
        .collect();
    collapse_ws(&cleaned.replace('\u{200c}', " ")).to_lowercase()
}

/// Strip common Persian plural suffixes so plural/singular wording variants of a glossary term
/// still satisfy each other (e.g. «جادوگران» ↔ «غیرجادوگر», «لنس‌ها» ↔ «لنس»).
fn fa_stem(t: &str) -> &str {
    for suf in ["هایی", "های", "ها", "ان"] {
        if let Some(stem) = t.strip_suffix(suf) {
            if stem.chars().count() >= 3 {
                return stem;
            }
        }
    }
    t
}

/// Persian tokens that only mark plural/ezafe and may be omitted or expressed differently.
fn fa_optional_marker(t: &str) -> bool {
    matches!(
        t,
        "ی" | "یِ" | "ها" | "های" | "هایی" | "هایم" | "هایت" | "هایش"
    )
}

/// Match one glossary target token against a translation token, tolerating attached Persian
/// prefixes/suffixes (e.g. «غیرجادوگر» contains «جادوگر») and plural/singular stems.
fn fa_token_match(tt: &str, dt: &str) -> bool {
    if tt == dt {
        return true;
    }
    let dt_len = dt.chars().count();
    if dt_len >= 3 && tt.contains(dt) {
        return true;
    }
    let st = fa_stem(dt);
    if st != dt && st.chars().count() >= 3 && (tt == st || tt.contains(st)) {
        return true;
    }
    let stt = fa_stem(tt);
    if stt != tt {
        if dt_len >= 3 && (dt == stt || dt.contains(stt) || stt.contains(dt)) {
            return true;
        }
        if stt == st && st.chars().count() >= 3 {
            return true;
        }
    }
    false
}

/// True when a glossary target appears in the translation allowing a few intervening words
/// (Persian often inserts adjectives/ezafe inside names, e.g. «آکادمی معروف زایرس» still uses the
/// glossary term «آکادمی زایرس»), plural/singular stem variants, and optional ezafe/plural markers.
fn glossary_target_present(tr_loose: &str, dst_loose: &str) -> bool {
    if tr_loose.contains(dst_loose) {
        return true;
    }
    let trim_token = |t: &str| -> String {
        t.trim_matches(|c: char| {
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
                        | ')'
                        | '('
                        | ']'
                        | '['
                        | '-'
                        | '—'
                        | 'ـ'
                )
                || ('\u{064B}'..='\u{0652}').contains(&c)
                || c == '\u{0670}'
        })
        .to_string()
    };
    let dst_tokens: Vec<String> = dst_loose
        .split_whitespace()
        .map(trim_token)
        .filter(|t| !t.is_empty())
        .collect();
    if dst_tokens.is_empty() {
        return false;
    }
    let tr_tokens: Vec<String> = tr_loose.split_whitespace().map(trim_token).collect();
    let mut cursor = 0usize;
    let mut last_pos: Option<usize> = None;
    let mut matched = 0usize;
    for dt in &dst_tokens {
        let mut found = None;
        for (i, tt) in tr_tokens.iter().enumerate().skip(cursor) {
            if fa_token_match(tt, dt) {
                found = Some(i);
                break;
            }
        }
        let Some(pos) = found else {
            if fa_optional_marker(dt) {
                continue;
            }
            return false;
        };
        if let Some(prev) = last_pos {
            // allow at most 3 intervening words between consecutive glossary words
            if pos.saturating_sub(prev) > 4 {
                return false;
            }
        }
        matched += 1;
        last_pos = Some(pos);
        cursor = pos + 1;
    }
    matched > 0
}

/// Persian cardinal/ordinal words for small numbers, so "2ND DIVISION" -> «لشکر دوم»
/// is accepted as preserving the number 2 instead of demanding a literal digit.
fn fa_number_words(token: &str) -> &'static [&'static str] {
    match token {
        "0" => &["صفر"],
        "1" => &["یک", "اول", "اولین", "یکم", "نخست", "نخستین"],
        "2" => &["دو", "دوم", "دومین"],
        "3" => &["سه", "سوم", "سومین"],
        "4" => &["چهار", "چهارم", "چهارمین"],
        "5" => &["پنج", "پنجم", "پنجمین"],
        "6" => &["شش", "ششم", "ششمین"],
        "7" => &["هفت", "هفتم", "هفتمین"],
        "8" => &["هشت", "هشتم", "هشتمین"],
        "9" => &["نه", "نهم", "نهمین"],
        "10" => &["ده", "دهم", "دهمین"],
        "11" => &["یازده", "یازدهم"],
        "12" => &["دوازده", "دوازدهم"],
        "20" => &["بیست", "بیستم"],
        "30" => &["سی", "سی‌ام", "سیم"],
        "100" => &["صد", "صدم"],
        "1000" => &["هزار", "هزارم"],
        _ => &[],
    }
}

/// Value of a Persian cardinal/ordinal number word token (0..1000 scales).
fn fa_word_value(tok: &str) -> Option<u64> {
    let t = tok
        .strip_prefix('و')
        .filter(|r| !r.is_empty())
        .unwrap_or(tok);
    let t = t
        .strip_suffix("مین")
        .or_else(|| t.strip_suffix("ام"))
        .or_else(|| t.strip_suffix('م'))
        .unwrap_or(t);
    Some(match t {
        "صفر" => 0,
        "یک" | "اول" | "نخست" | "یکی" => 1,
        "دو" => 2,
        "سه" => 3,
        "چهار" => 4,
        "پنج" => 5,
        "شش" => 6,
        "هفت" => 7,
        "هشت" => 8,
        "نه" => 9,
        "ده" | "دهم" => 10,
        "یازده" | "یازدهم" => 11,
        "دوازده" | "دوازدهم" => 12,
        "سیزده" | "سیزدهم" => 13,
        "چهارده" | "چهاردهم" => 14,
        "پانزده" | "پانزدهم" => 15,
        "شانزده" | "شانزدهم" => 16,
        "هفده" | "هفدهم" => 17,
        "هجده" | "هجدهم" => 18,
        "نوزده" | "نوزدهم" => 19,
        "بیست" | "بیستم" => 20,
        "سی" | "سیم" | "سی‌ام" => 30,
        "چهل" | "چهلم" => 40,
        "پنجاه" | "پنجاهم" => 50,
        "شصت" | "شصتم" => 60,
        "هفتاد" | "هفتادم" => 70,
        "هشتاد" | "هشتادم" => 80,
        "نود" | "نودم" => 90,
        "صد" | "صدم" => 100,
        "دویست" | "دویستم" => 200,
        "سیصد" | "سیصدم" => 300,
        "چهارصد" | "چهارصدم" => 400,
        "پانصد" | "پانصدم" => 500,
        "ششصد" | "ششصدم" => 600,
        "هفتصد" | "هفتصدم" => 700,
        "هشتصد" | "هشتصدم" => 800,
        "نهصد" | "نهصدم" => 900,
        "هزار" | "هزارم" => 1000,
        _ => return None,
    })
}

fn contains_fa_number_word(tr: &str, num: &str) -> bool {
    let tokens: Vec<String> = tr
        .replace(['\u{200c}', '\u{200f}', '\u{200e}'], " ")
        .split(|c: char| !c.is_alphanumeric())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let words = fa_number_words(num);
    if tokens.iter().any(|t| {
        words.iter().any(|w| {
            if t == w {
                return true;
            }
            // Accept common Persian clitics/suffixes attached to a number word:
            // e.g. «یکه» (یک + است colloquial), «یکی», «دوتا»، «سومی‌ها».
            t.strip_prefix(w).is_some_and(|rest| {
                matches!(
                    rest,
                    "ه" | "ی"
                        | "ست"
                        | "یست"
                        | "اند"
                        | "یم"
                        | "ید"
                        | "ند"
                        | "تا"
                        | "های"
                        | "هایی"
                )
            })
        })
    }) {
        return true;
    }
    // Composite Persian numbers: «بیست و ششمین» / «بیست‌وششمین» => 26.
    let target = num.parse::<u64>().ok();
    let mut run: Vec<u64> = Vec::new();
    let mut best: Vec<u64> = Vec::new();
    for t in &tokens {
        if t == "و" {
            continue;
        }
        if let Some(v) = fa_word_value(t) {
            run.push(v);
        } else if !run.is_empty() {
            if run.len() > best.len() {
                best = run.clone();
            }
            run.clear();
        }
    }
    if run.len() > best.len() {
        best = run;
    }
    if let Some(target) = target {
        let mut acc = 0u64;
        for v in &best {
            acc += v;
            if acc == target {
                return true;
            }
        }
    }
    false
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

/// True when the text contains Persian or Arabic-Indic digits (used for stat-only system lines).
fn has_fa_digits(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '۰'..='۹' | '٠'..='٩'))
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

/// Extract digit runs (e.g. "31", "172", "174"). Thousands separators between digits
/// (`,` `٬` `،` `'`) are ignored so "10000,000" and «۱۰٬۰۰۰٬۰۰۰» both normalize to the same
/// numeric string instead of splitting into different digit runs.
fn numbers_in(s: &str) -> Vec<String> {
    let ascii = ascii_digits(s);
    let chars: Vec<char> = ascii.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_digit() {
            cur.push(c);
        } else if matches!(c, ',' | '٬' | '،' | '\'')
            && !cur.is_empty()
            && chars.get(i + 1).is_some_and(|nc| nc.is_ascii_digit())
        {
            continue;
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
        // Mathematical/symbolic lines (e.g. "S = ½ + ¼ + ⅛...") legitimately stay unchanged;
        // a lone variable letter plus operators/fractions is not untranslated prose.
        let symbolic_line = src_alpha <= 2
            && src
                .chars()
                .any(|c| c.is_ascii_digit() || "½¼¾⅛⅜⅝⅞⅕⅖⅗⅘⅙⅚⅐⅑⅒+-=×÷*/^<>≈≠".contains(c));
        // 1) unchanged source text / no target-script output
        if !only_symbols && !symbolic_line && !src_norm.is_empty() && src_norm == tr_norm {
            issues.push(QaIssue {
                index: i,
                kind: "untranslated".into(),
                detail: format!(
                    "translation is identical to the source (\"{}\")",
                    src.chars().take(40).collect::<String>()
                ),
            });
        } else if fa
            && src_alpha >= 2
            && persian_chars(tr) == 0
            && !(kind == "system" && has_fa_digits(tr))
        {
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
            // 2) required glossary terms. When a longer glossary term contains a shorter one
            // (e.g. "Kyoto Jujutsu High" vs generic "Jujutsu High" with different Persian
            // targets), enforce only the longest matching terms so the requirements can never
            // contradict each other.
            let tr_loose = loose(tr);
            let matched: Vec<(&String, &String)> = cfg
                .style
                .glossary
                .iter()
                .filter(|(g_src, g_dst)| {
                    g_src.trim().chars().count() >= 2
                        && !g_dst.trim().is_empty()
                        && contains_source_term(src, g_src)
                })
                .collect();
            for (g_src, g_dst) in &matched {
                let shadowed = matched.iter().any(|(other_src, _)| {
                    other_src.chars().count() > g_src.chars().count()
                        && other_src.to_lowercase().contains(&g_src.to_lowercase())
                });
                if shadowed {
                    continue;
                }
                if !glossary_target_present(&tr_loose, &loose(g_dst)) {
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
                        .filter(|n| {
                            !tr_nums.iter().any(|t| t == n) && !contains_fa_number_word(tr, n)
                        })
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

/// Full QA report over one cache/annotation path (for CLI `kumo qa` and MCP `kumo_qa`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QaDetail {
    pub file: String,
    pub index: usize,
    pub kind: String,
    pub source: String,
    pub translation: String,
    pub issue_kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QaReport {
    pub pages: usize,
    pub bubbles: usize,
    pub issues: usize,
    pub by_kind: BTreeMap<String, usize>,
    pub details: Vec<QaDetail>,
}

fn annotation_files(path: &Path) -> Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    if !path.is_dir() {
        bail!("path not found: {}", path.display());
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in walkdir::WalkDir::new(path)
        .max_depth(5)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        let p = entry.path();
        if !entry.file_type().is_file() {
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        // prefer obvious annotation/cache locations; still accept any JSON with a bubbles array
        let parent_ok = p
            .parent()
            .map(|d| {
                let n = d.file_name().and_then(|x| x.to_str()).unwrap_or("");
                matches!(n, "annotations" | "_cache")
            })
            .unwrap_or(false)
            || p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".annotations.json") || n.ends_with(".kumo.json"))
                .unwrap_or(false);
        if !parent_ok {
            // fall back to content check for sidecar files
            if let Ok(txt) = std::fs::read_to_string(p) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                    if v.get("bubbles").and_then(|b| b.as_array()).is_some() {
                        files.push(p.to_path_buf());
                    }
                }
            }
            continue;
        }
        files.push(p.to_path_buf());
    }
    files.sort();
    files.dedup();
    // keep only annotation JSONs (skip e.g. report/config files in _cache dirs)
    let mut out = Vec::new();
    for f in files {
        if let Ok(txt) = std::fs::read_to_string(&f) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                if v.get("bubbles").and_then(|b| b.as_array()).is_some() {
                    out.push(f);
                }
            }
        }
    }
    if out.len() > 300 {
        out.truncate(300);
    }
    Ok(out)
}

/// Run QA over cached annotations / sidecar JSON under `path`. Auto-merges a nearby
/// `glossary.toml` (or an explicit glossary file) so glossary checks use the series rules.
pub fn check_path(cfg: &Config, path: &Path, glossary_file: Option<&Path>) -> Result<QaReport> {
    let mut cfg = cfg.clone();
    if let Some(gp) = crate::glossary::find_glossary(path, None, glossary_file) {
        if gp.is_file() {
            if let Ok(g) = GlossaryFile::load(&gp) {
                crate::glossary::merge_into_config(&mut cfg, &g);
            }
        }
    }
    let files = annotation_files(path)?;
    if files.is_empty() {
        bail!(
            "no annotation caches or sidecar JSON files found under {} (run kumo translate --annotations-only first or pass an output folder)",
            path.display()
        );
    }
    let mut report = QaReport::default();
    for f in files {
        let Ok(txt) = std::fs::read_to_string(&f) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            continue;
        };
        let bubbles = parse_annotations(&v);
        if bubbles.is_empty() {
            continue;
        }
        report.pages += 1;
        report.bubbles += bubbles.len();
        let issues = check_bubbles(&bubbles, &cfg);
        // normalise separators so JSON reports are identical on Linux and Windows
        let file_label = f
            .strip_prefix(path)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        for is in issues {
            *report.by_kind.entry(is.kind.clone()).or_insert(0) += 1;
            let b = bubbles.get(is.index);
            report.details.push(QaDetail {
                file: file_label.clone(),
                index: is.index,
                kind: b
                    .map(|b| b.effective_kind().to_string())
                    .unwrap_or_default(),
                source: b.map(|b| b.text.clone()).unwrap_or_default(),
                translation: b.map(|b| b.translation().to_string()).unwrap_or_default(),
                issue_kind: is.kind,
                detail: is.detail,
            });
        }
    }
    report.issues = report.details.len();
    Ok(report)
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
    fn qa_check_path_reports_issues_with_glossary() {
        let dir = std::env::temp_dir().join(format!("kumo-qa-path-{}", std::process::id()));
        let cache = dir.join("out/_cache/annotations");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(
            dir.join("out/glossary.toml"),
            "series = \"T\"\n[terms]\n\"aura\" = \"اورا\"\n",
        )
        .unwrap();
        std::fs::write(
            cache.join("001.annotations.json"),
            r#"{"bubbles":[{"type":"speech","text":"The aura is strong!","translated":"انرژی قویه!","bbox":[0,0,500,500]}]}"#,
        )
        .unwrap();
        let rep = check_path(&Config::default(), &dir.join("out"), None).unwrap();
        assert_eq!(rep.pages, 1);
        assert_eq!(rep.issues, 1);
        assert_eq!(rep.by_kind["glossary_missing"], 1);
        assert_eq!(
            rep.details[0].file,
            "_cache/annotations/001.annotations.json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn system_stat_lines_with_persian_digits_are_not_untranslated() {
        let cfg = Config::default();
        // A stat-only system line has no Persian letters, but it is translated when its
        // numbers are in Persian digits and the HP/MP label stays Latin.
        let ok = vec![bubble("[MP : 109,433]", "[MP: ۱۰۹٬۴۳۳]", "system")];
        assert!(check_bubbles(&ok, &cfg).is_empty());
        // Still identical to the source / no Persian digits -> flagged.
        let bad = vec![bubble("[MP : 109,433]", "[MP : 109,433]", "system")];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "untranslated"));
        // A spoken line with no Persian letters is still flagged even if it has digits.
        let speech = vec![bubble("I have 31 apples.", "31", "speech")];
        assert!(check_bubbles(&speech, &cfg)
            .iter()
            .any(|i| i.kind == "untranslated"));
    }

    #[test]
    fn glossary_target_allows_intervening_persian_modifiers() {
        let mut cfg = Config::default();
        cfg.style
            .glossary
            .insert("Xyrus Academy".into(), "آکادمی زایرس".into());
        cfg.style
            .glossary
            .insert("Arthur Leywin".into(), "آرتور لیوین".into());
        let ok = vec![bubble(
            "CAN'T BELIEVE MY BOY IS ATTENDING THE FAMOUS XYRUS ACADEMY!",
            "باورم نمی‌شه پسر من داره توی آکادمی معروف زایرس درس می‌خونه!",
            "speech",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let ok2 = vec![bubble(
            "Arthur Leywin is here.",
            "آرتورِ جوان لیوین اینجاست.",
            "speech",
        )];
        assert!(check_bubbles(&ok2, &cfg).is_empty());
        // missing target word is still reported
        let bad = vec![bubble(
            "I know Xyrus Academy.",
            "من آکادمی جادویی را می‌شناسم.",
            "speech",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "glossary_missing"));
        // single-word targets stay strict
        let mut cfg2 = Config::default();
        cfg2.style.glossary.insert("aura".into(), "اورا".into());
        let bad2 = vec![bubble("The aura is strong.", "انرژی درونی قویه.", "speech")];
        assert!(check_bubbles(&bad2, &cfg2)
            .iter()
            .any(|i| i.kind == "glossary_missing"));
    }

    #[test]
    fn persian_composite_number_words_satisfy_number_qa() {
        let cfg = Config::default();
        let ok = vec![bubble(
            "26TH HEAD OF THE ZEN'IN FAMILY NAOBITO ZEN'IN",
            "بیست‌وششمین رئیس خاندان زنین، نائوبیتو زنین",
            "free",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble(
            "26TH HEAD OF THE ZEN'IN FAMILY",
            "بیستمین رئیس خاندان زنین",
            "free",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "numbers_missing"));
    }

    #[test]
    fn glossary_prefers_longest_specific_place_term() {
        let mut cfg = Config::default();
        cfg.style
            .glossary
            .insert("Jujutsu High".into(), "دبیرستان جوجوتسوی توکیو".into());
        cfg.style.glossary.insert(
            "Kyoto Jujutsu High".into(),
            "دبیرستان جوجوتسوی کیوتو".into(),
        );
        let ok = vec![bubble(
            "KYOTO JUJUTSU HIGH SCHOOL THIRD-YEAR MOMO NISHIMIYA",
            "مومو نیشیمیا، دانش‌آموز سال‌سوم دبیرستان جوجوتسوی کیوتو",
            "free",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble(
            "KYOTO JUJUTSU HIGH SCHOOL THIRD-YEAR MOMO NISHIMIYA",
            "مومو نیشیمیا، دانش‌آموز سال‌سوم دبیرستان جوجوتسوی توکیو",
            "free",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "glossary_missing"));
    }

    #[test]
    fn glossary_target_ignores_optional_diacritics() {
        let mut cfg = Config::default();
        cfg.style.glossary.insert("Ellie".into(), "الی".into());
        let b = vec![bubble("HUH? E-ELLIE?!", "ها؟ اِ... اِلی؟!", "speech")];
        assert!(
            check_bubbles(&b, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&b, &cfg)
        );
    }

    #[test]
    fn persian_number_words_satisfy_number_qa() {
        let cfg = Config::default();
        let ok = vec![bubble(
            "...CAPTAIN JARNAS AUDDYR, OF THE 2ND DIVISION.",
            "...سروان جارناس اودیر، از لشکر دوم.",
            "speech",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble(
            "There are 7 doors here.",
            "اینجا چند تا در هست.",
            "speech",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "numbers_missing"));
    }

    #[test]
    fn persian_number_word_with_clitic_satisfies_number_qa() {
        let cfg = Config::default();
        let ok = vec![bubble(
            "THIS IS THE SEMI-GRADE 1 CURSED SPIRIT WE'RE RELEASING INTO THE AREA.",
            "این روح نفرین‌شده‌ی نیمه‌درجه یکه که داریم تو منطقه رها می‌کنیم.",
            "speech",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble(
            "THIS IS THE SEMI-GRADE 1 CURSED SPIRIT.",
            "این روح نفرین‌شده‌ی نیمه‌درجه‌ست.",
            "speech",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "numbers_missing"));
    }

    #[test]
    fn numbers_with_thousands_separators_compare_by_value() {
        let cfg = Config::default();
        let ok = vec![bubble(
            "SATORU GOJO *10000,000",
            "ساتورو گوجو ۱۰٬۰۰۰٬۰۰۰",
            "speech",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble(
            "SATORU GOJO *10000,000",
            "ساتورو گوجو ۱۰٬۰۰۰",
            "speech",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "numbers_missing"));
    }

    #[test]
    fn symbolic_formula_lines_may_stay_unchanged() {
        let cfg = Config::default();
        let ok = vec![bubble("S = ½ + ¼ + ⅛...", "S = ½ + ¼ + ⅛...", "free")];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let bad = vec![bubble("Hello there.", "Hello there.", "speech")];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "untranslated"));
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

    #[test]
    fn glossary_target_accepts_persian_plural_and_ezafe_variants() {
        let mut cfg = Config::default();
        cfg.style
            .glossary
            .insert("Jujutsu Sorcerers".into(), "جادوگران جوجوتسو".into());
        cfg.style
            .glossary
            .insert("Special Grade".into(), "درجه‌ی ویژه".into());
        let ok = vec![bubble(
            "AN UNNAMED APPARITION WAS WITNESSED BY MULTIPLE NON-JUJUTSU SORCERERS.",
            "یک تجسم بی‌نام توسط چندین غیرجادوگر جوجوتسو دیده شد.",
            "narration",
        )];
        assert!(
            check_bubbles(&ok, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok, &cfg)
        );
        let ok2 = vec![bubble(
            "A SPECIAL GRADE SPIRIT APPEARED.",
            "یک روح درجه ویژه ظاهر شد.",
            "narration",
        )];
        assert!(
            check_bubbles(&ok2, &cfg).is_empty(),
            "{:?}",
            check_bubbles(&ok2, &cfg)
        );
        // a genuinely missing glossary term is still reported
        let bad = vec![bubble(
            "MULTIPLE NON-JUJUTSU SORCERERS SAW IT.",
            "چندین نفر آن را دیدند.",
            "narration",
        )];
        assert!(check_bubbles(&bad, &cfg)
            .iter()
            .any(|i| i.kind == "glossary_missing"));
    }
}
