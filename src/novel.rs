//! KUMO Novel — light novel / web novel translation pipeline.
//!
//! Input: `.epub`, `.txt`, `.md`, `.html`/`.xhtml` or a folder of text files.
//! Output: print-ready Persian PDF (A4, rasterised with cosmic-text), EPUB 3 with embedded
//! Vazirmatn fonts + RTL styling, Markdown, plain text and optional page previews.
//! Uses the same glossary / translation memory / review settings as manga translation, with a
//! dedicated literary prompt, context history, corrective retries, resumable per-chapter caches
//! and budget-aware batching (failed batches are split in half automatically).

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::{ensure_dir, Config};
use crate::glossary::{self, GlossaryFile};
use crate::model::Bubble;
use crate::pdf::{encode_jpeg, write_pdf_refs_bookmarks, JpegPage};
use crate::pipeline::clear_old_pages;
use crate::qa;
use crate::render::aura_background;
use crate::text::{
    Rect, TextEngine, FAMILY_DISPLAY, FAMILY_NORMAL, FONT_VAZIR_BOLD, FONT_VAZIR_REGULAR,
};
use crate::tm::{self, TranslationMemory};
use crate::translate::{mock_translate, normalize_quality, parse_translation_array, polish_fa};
use crate::util::{
    commit_tmp, html_escape, natural_cmp, temp_sibling, write_atomic, write_atomic_str,
};

pub struct NovelOptions {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub formats: Option<Vec<String>>,
    pub mock: bool,
    pub force: bool,
    pub glossary: Option<PathBuf>,
    pub series: Option<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub tone: Option<String>,
    pub json: bool,
    /// fast | balanced | high | ultra
    pub quality: Option<String>,
    /// Explicit story-bible.md path.
    pub bible: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NovelChapter {
    pub title: String,
    pub paragraphs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NovelDoc {
    pub title: String,
    pub author: String,
    pub chapters: Vec<NovelChapter>,
    #[serde(default)]
    pub source_format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pairs {
    pub title_source: String,
    pub title_translated: String,
    pub paragraphs: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranslatedDoc {
    pub title: String,
    pub source_title: String,
    pub author: String,
    pub language: String,
    pub chapters: Vec<Pairs>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NovelRecord {
    pub timestamp: String,
    pub title: String,
    pub source: String,
    pub target_language: String,
    pub chapters: usize,
    pub paragraphs: usize,
    pub translated: usize,
    pub tm_hits: usize,
    pub pages: usize,
    pub duration_secs: f64,
    pub glossary: String,
    pub formats: Vec<String>,
    pub pdf: String,
    pub epub: String,
    pub md: String,
    pub txt: String,
    #[serde(default)]
    pub quality_mode: String,
    #[serde(default)]
    pub qa_remaining: usize,
}

/// Normalise novel output formats (pdf, epub, md, txt, pages, all).
pub fn normalize_novel_formats(input: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let push = |f: &str, out: &mut Vec<String>| {
        if !out.iter().any(|x| x == f) {
            out.push(f.to_string());
        }
    };
    for raw in input {
        for part in raw.split([',', ';', ' ']) {
            let p = part.trim().to_lowercase();
            if p.is_empty() {
                continue;
            }
            match p.as_str() {
                "pdf" => push("pdf", &mut out),
                "epub" => push("epub", &mut out),
                "md" | "markdown" => push("md", &mut out),
                "txt" | "text" => push("txt", &mut out),
                "pages" | "jpg" | "jpeg" | "images" | "img" => push("pages", &mut out),
                "all" => {
                    for f in ["pdf", "epub", "md", "txt", "pages"] {
                        push(f, &mut out);
                    }
                }
                other => bail!(
                    "unknown novel format '{other}' (supported: pdf, epub, md, txt, pages, all)"
                ),
            }
        }
    }
    if out.is_empty() {
        bail!("no novel output formats selected");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Text utilities: html, markdown, chapter splitting
// ---------------------------------------------------------------------------

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let semi = after.find(';').filter(|&i| i <= 10);
        let Some(semi) = semi else {
            out.push('&');
            rest = &after[1..];
            continue;
        };
        let ent = &after[1..semi];
        let decoded: Option<String> = match ent {
            "amp" => Some("&".into()),
            "lt" => Some("<".into()),
            "gt" => Some(">".into()),
            "quot" => Some("\"".into()),
            "apos" | "#39" | "#x27" | "#X27" => Some("'".into()),
            "nbsp" => Some(" ".into()),
            "mdash" => Some("—".into()),
            "ndash" => Some("–".into()),
            "hellip" => Some("…".into()),
            "laquo" => Some("«".into()),
            "raquo" => Some("»".into()),
            "ldquo" => Some("“".into()),
            "rdquo" => Some("”".into()),
            "lsquo" => Some("‘".into()),
            "rsquo" => Some("’".into()),
            "copy" => Some("©".into()),
            _ => {
                if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                } else {
                    None
                }
            }
        };
        match decoded {
            Some(d) => {
                out.push_str(&d);
                rest = &after[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// Remove `<tag ...>...</tag>` blocks case-insensitively.
fn remove_tag_block(html: &str, tag: &str) -> String {
    let mut s = html.to_string();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    loop {
        let lower = s.to_lowercase();
        let Some(start) = lower.find(&open) else {
            break;
        };
        // avoid removing e.g. <header> when tag is "head"
        let after = s[start + open.len()..].chars().next();
        if !after.map(|c| c.is_whitespace() || c == '>').unwrap_or(true) {
            // not actually this tag: replace the occurrence marker to continue searching
            let mut replaced = String::new();
            replaced.push_str(&s[..start]);
            replaced.push_str("<_kumo_");
            replaced.push_str(&s[start + 1..]);
            s = replaced;
            continue;
        }
        let Some(gt) = s[start..].find('>') else {
            break;
        };
        let body_start = start + gt + 1;
        let lower2 = s.to_lowercase();
        let Some(rel_end) = lower2[body_start..].find(&close) else {
            // unclosed: drop to end
            s.truncate(start);
            break;
        };
        let end = body_start + rel_end + close.len();
        s.replace_range(start..end, " ");
    }
    s.replace("<_kumo_", "<")
}

fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    let lower = xml.to_lowercase();
    let open = format!("<{}", tag);
    let start = lower.find(&open)?;
    let after = xml[start + open.len()..].chars().next();
    if !after
        .map(|c| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(true)
    {
        return None;
    }
    let gt = lower[start..].find('>')? + start;
    let close_pat = format!("</{}>", tag);
    let close = lower[gt + 1..].find(&close_pat)? + gt + 1;
    let raw = &xml[gt + 1..close];
    let txt = collapse_ws(&decode_entities(&strip_tags(raw)));
    if txt.is_empty() {
        None
    } else {
        Some(txt)
    }
}

/// Minimal HTML/XHTML → (title candidate, paragraphs) converter with entity decoding and
/// block-level line breaks. Good enough for EPUB chapters and HTML novels.
pub fn html_to_content(html: &str) -> (Option<String>, Vec<String>) {
    let title_tag = extract_tag_text(html, "title");
    let heading = extract_tag_text(html, "h1")
        .or_else(|| extract_tag_text(html, "h2"))
        .or_else(|| extract_tag_text(html, "h3"));
    let mut s = html.to_string();
    // strip comments
    while let Some(a) = s.find("<!--") {
        if let Some(b) = s[a + 4..].find("-->") {
            s.replace_range(a..a + 4 + b + 3, " ");
        } else {
            s.truncate(a);
            break;
        }
    }
    for tag in ["script", "style", "head", "nav", "svg"] {
        s = remove_tag_block(&s, tag);
    }
    // the first h1/h2/h3 is used as the chapter title; drop that element from the body paragraphs
    {
        let lower = s.to_lowercase();
        let mut best: Option<(usize, &str)> = None;
        for h in ["h1", "h2", "h3"] {
            let pat = format!("<{h}");
            if let Some(pos) = lower.find(&pat) {
                let boundary_ok = s[pos + pat.len()..]
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace() || c == '>')
                    .unwrap_or(true);
                if boundary_ok && best.map(|(p, _)| pos < p).unwrap_or(true) {
                    best = Some((pos, h));
                }
            }
        }
        if let Some((start, h)) = best {
            let close = format!("</{h}>");
            if let Some(rel) = lower[start..].find(&close) {
                s.replace_range(start..start + rel + close.len(), " ");
            }
        }
    }
    // replace block-level tags with newlines / spaces
    let mut text = String::new();
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < s.len() {
        if bytes[i] == b'<' {
            if let Some(rel) = s[i..].find('>') {
                let tag = &s[i + 1..i + rel];
                let tname: String = tag
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_lowercase();
                if matches!(
                    tname.as_str(),
                    "p" | "div"
                        | "br"
                        | "li"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "blockquote"
                        | "section"
                        | "article"
                        | "hr"
                ) {
                    text.push('\n');
                } else if !tname.is_empty() {
                    text.push(' ');
                }
                i += rel + 1;
                continue;
            }
        }
        let next = s[i..].find('<').map(|x| i + x).unwrap_or(s.len());
        if next > i {
            text.push_str(&decode_entities(&s[i..next]));
        }
        i = next;
    }
    let mut paragraphs: Vec<String> = Vec::new();
    for line in text.lines() {
        let l = collapse_ws(line);
        if l.is_empty() {
            continue;
        }
        if l == "* * *" || l == "***" || l == "❖" {
            paragraphs.push("❖".into());
        } else {
            paragraphs.extend(split_long_paragraph(&l, 900));
        }
    }
    let title = heading.or(title_tag);
    (title, paragraphs)
}

fn strip_md_links(s: &str) -> String {
    // [text](url) -> text ; ![alt](url) -> ""
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            // image: skip entirely
            if let Some(end) = find_md_link_end(&chars, i + 1) {
                i = end;
                continue;
            }
        }
        if chars[i] == '[' {
            if let Some(end) = find_md_link_end(&chars, i) {
                // extract label between [ and ]
                let mut j = i + 1;
                let mut label = String::new();
                while j < chars.len() && chars[j] != ']' {
                    label.push(chars[j]);
                    j += 1;
                }
                out.push_str(&label);
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Returns index just after `](...)` starting at `[` index, or None.
fn find_md_link_end(chars: &[char], start: usize) -> Option<usize> {
    let mut j = start + 1;
    while j < chars.len() && chars[j] != ']' {
        j += 1;
    }
    if j + 1 >= chars.len() || chars[j] != ']' || chars[j + 1] != '(' {
        return None;
    }
    j += 2;
    while j < chars.len() && chars[j] != ')' {
        j += 1;
    }
    if j < chars.len() {
        Some(j + 1)
    } else {
        None
    }
}

fn clean_md_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed == "* * *" || trimmed == "***" || trimmed == "---" || trimmed == "___" {
        return "❖".into();
    }
    let mut s = trimmed.trim_start_matches('>').trim().to_string();
    s = s.trim_start_matches('#').trim().to_string();
    s = strip_md_links(&s);
    s = s.replace("**", "").replace("__", "").replace('`', "");
    // strip single * emphasis markers but keep normal text
    if s.contains('*') {
        s = s.replace('*', "");
    }
    // list markers
    let list_trim = s.trim_start();
    if let Some(rest) = list_trim
        .strip_prefix("- ")
        .or_else(|| list_trim.strip_prefix("* "))
    {
        s = rest.trim().to_string();
    }
    collapse_ws(&s)
}

fn hard_split_words(s: &str, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for w in s.split_whitespace() {
        let wl = w.chars().count();
        if cur_len > 0 && cur_len + 1 + wl > max_chars {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        if wl > max_chars {
            // a single unbreakable token: hard split by chars
            for chunk in w.chars().collect::<Vec<_>>().chunks(max_chars) {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    cur_len = 0;
                }
                out.push(chunk.iter().collect());
            }
            continue;
        }
        if cur_len > 0 {
            cur.push(' ');
            cur_len += 1;
        }
        cur.push_str(w);
        cur_len += wl;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Split very long paragraphs at sentence boundaries so every paragraph fits a print page.
pub fn split_long_paragraph(text: &str, max_chars: usize) -> Vec<String> {
    if text.chars().count() <= max_chars {
        return vec![text.trim().to_string()];
    }
    let mut sentences: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut it = text.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(c, '.' | '!' | '?' | '؟' | '…') {
            let next_ws = it.peek().map(|(_, n)| n.is_whitespace()).unwrap_or(true);
            if next_ws {
                let end = i + c.len_utf8();
                sentences.push(text[start..end].trim().to_string());
                start = end;
            }
        }
    }
    if start < text.len() {
        let tail = text[start..].trim();
        if !tail.is_empty() {
            sentences.push(tail.to_string());
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_len = 0usize;
    for s in sentences {
        if s.is_empty() {
            continue;
        }
        let sl = s.chars().count();
        if sl > max_chars {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
                cur_len = 0;
            }
            out.extend(hard_split_words(&s, max_chars));
            continue;
        }
        if cur_len > 0 && cur_len + 1 + sl > max_chars {
            out.push(std::mem::take(&mut cur));
            cur_len = 0;
        }
        if cur_len > 0 {
            cur.push(' ');
            cur_len += 1;
        }
        cur.push_str(&s);
        cur_len += sl;
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        out.push(text.trim().to_string());
    }
    out
}

fn lines_to_paragraphs(lines: &[String], markdown: bool) -> Vec<String> {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let flush = |cur: &mut Vec<String>, paragraphs: &mut Vec<String>| {
        if cur.is_empty() {
            return;
        }
        let joined = cur.join(" ");
        cur.clear();
        let joined = if markdown {
            strip_md_links(&joined)
                .replace("**", "")
                .replace("__", "")
                .replace('`', "")
        } else {
            joined
        };
        let j = collapse_ws(&joined);
        if j == "* * *" || j == "***" || j == "---" || j == "❖" {
            paragraphs.push("❖".into());
        } else if !j.is_empty() {
            paragraphs.extend(split_long_paragraph(&j, 900));
        }
    };
    for raw in lines {
        let cleaned = if markdown {
            clean_md_line(raw)
        } else {
            collapse_ws(raw.trim())
        };
        if cleaned.is_empty() {
            flush(&mut cur, &mut paragraphs);
        } else if cleaned == "❖" {
            flush(&mut cur, &mut paragraphs);
            paragraphs.push("❖".into());
        } else {
            cur.push(cleaned);
        }
    }
    flush(&mut cur, &mut paragraphs);
    paragraphs
}

fn looks_like_chapter_heading(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.chars().count() > 90 {
        return false;
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.is_empty() || words.len() > 14 {
        return false;
    }
    // a heading normally has no sentence-ending period (allow "Ch. 12")
    if t.ends_with('.') && !words[0].to_lowercase().starts_with("ch") {
        return false;
    }
    let first = words[0]
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '#' && c != 'ف')
        .to_lowercase();
    let keywords = [
        "chapter",
        "ch.",
        "ch",
        "prologue",
        "epilogue",
        "part",
        "volume",
        "interlude",
        "act",
        "extra",
        "afterword",
        "side",
        "فصل",
        "بخش",
        "پیش‌گفتار",
        "پس‌گفتار",
        "دیباچه",
        "ضمیمه",
        "سرآغاز",
    ];
    if !keywords.contains(&first.as_str()) {
        return false;
    }
    // require a number/roman/colon/dash or a second word for "Prologue"-style headings
    if matches!(
        first.as_str(),
        "prologue"
            | "epilogue"
            | "afterword"
            | "پیش‌گفتار"
            | "پس‌گفتار"
            | "دیباچه"
            | "سرآغاز"
            | "ضمیمه"
    ) {
        return words.len() <= 6;
    }
    if words.len() == 1 {
        // e.g. "Chapter" alone is not enough, but "Prologue" was handled above
        return false;
    }
    let second = words[1];
    second
        .chars()
        .next()
        .map(|c| {
            c.is_ascii_digit()
                || c.is_ascii_uppercase()
                || c == ':'
                || c == '-'
                || c == '#'
                || ('۰'..='۹').contains(&c)
        })
        .unwrap_or(false)
        || t.contains(':')
        || t.contains('—')
        || t.contains('-')
}

fn split_text_chapters(text: &str, markdown: bool, fallback_title: &str) -> Vec<NovelChapter> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
    let has_md_heading = lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("# ") || t.starts_with("## ")
    });
    let md_mode = markdown || has_md_heading;
    let mut chapters: Vec<NovelChapter> = Vec::new();
    let mut cur_title = String::new();
    let mut cur_lines: Vec<String> = Vec::new();
    let flush = |chapters: &mut Vec<NovelChapter>, title: &str, buf: &mut Vec<String>| {
        let paras = lines_to_paragraphs(buf, md_mode);
        buf.clear();
        if paras.is_empty() {
            return;
        }
        let t = if title.trim().is_empty() {
            fallback_title.to_string()
        } else {
            title.trim().to_string()
        };
        chapters.push(NovelChapter {
            title: t,
            paragraphs: paras,
        });
    };
    for raw in &lines {
        let trim = raw.trim();
        if md_mode {
            if let Some(rest) = trim.strip_prefix("## ") {
                flush(&mut chapters, &cur_title, &mut cur_lines);
                cur_title = rest.trim().to_string();
                continue;
            }
            if let Some(rest) = trim.strip_prefix("# ") {
                flush(&mut chapters, &cur_title, &mut cur_lines);
                cur_title = rest.trim().to_string();
                continue;
            }
        } else if looks_like_chapter_heading(trim) {
            flush(&mut chapters, &cur_title, &mut cur_lines);
            cur_title = trim.to_string();
            continue;
        }
        cur_lines.push(raw.clone());
    }
    flush(&mut chapters, &cur_title, &mut cur_lines);
    chapters
}

fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).to_string();
    }
    if bytes.len() & 1 == 0 {
        if bytes.starts_with(&[0xFF, 0xFE]) {
            let u: Vec<u16> = bytes[2..]
                .chunks(2)
                .filter_map(|c| {
                    if c.len() == 2 {
                        Some(u16::from_le_bytes([c[0], c[1]]))
                    } else {
                        None
                    }
                })
                .collect();
            return String::from_utf16_lossy(&u);
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            let u: Vec<u16> = bytes[2..]
                .chunks(2)
                .filter_map(|c| {
                    if c.len() == 2 {
                        Some(u16::from_be_bytes([c[0], c[1]]))
                    } else {
                        None
                    }
                })
                .collect();
            return String::from_utf16_lossy(&u);
        }
    }
    String::from_utf8_lossy(bytes).to_string()
}

// ---------------------------------------------------------------------------
// EPUB reader
// ---------------------------------------------------------------------------

fn attr_value(tag: &str, attr: &str) -> Option<String> {
    let mut from = 0usize;
    while let Some(pos) = tag[from..].find(attr) {
        let idx = from + pos;
        let before_ok = idx == 0
            || tag[..idx]
                .chars()
                .next_back()
                .map(|c| c.is_whitespace())
                .unwrap_or(true);
        let rest = tag[idx + attr.len()..].trim_start();
        if before_ok && rest.starts_with('=') {
            let after = rest[1..].trim_start();
            let quote = after.chars().next();
            if quote == Some('"') || quote == Some('\'') {
                let q = quote.unwrap();
                if let Some(end) = after[1..].find(q) {
                    return Some(decode_entities(&after[1..1 + end]));
                }
            }
        }
        from = idx + attr.len();
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn zip_path_join(base_dir: &str, href: &str) -> String {
    let href = href.split('#').next().unwrap_or(href);
    let decoded = percent_decode(href);
    let combined = if let Some(stripped) = decoded.strip_prefix('/') {
        stripped.to_string()
    } else if base_dir.is_empty() {
        decoded
    } else {
        format!("{}/{}", base_dir.trim_end_matches('/'), decoded)
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    parts.join("/")
}

fn read_zip_text(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    if archive.by_name(name).is_err() {
        // case-insensitive fallback
        let lower = name.to_lowercase();
        let mut alt: Option<String> = None;
        for i in 0..archive.len() {
            if let Ok(e) = archive.by_index_raw(i) {
                if e.name().to_lowercase() == lower {
                    alt = Some(e.name().to_string());
                    break;
                }
            }
        }
        let a = alt?;
        let mut entry = archive.by_name(&a).ok()?;
        let mut s = String::new();
        entry.read_to_string(&mut s).ok()?;
        return Some(s);
    }
    let mut entry = archive.by_name(name).ok()?;
    let mut s = String::new();
    entry.read_to_string(&mut s).ok()?;
    Some(s)
}

fn parse_epub(path: &Path) -> Result<NovelDoc> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("reading EPUB archive")?;
    let container = read_zip_text(&mut archive, "META-INF/container.xml")
        .context("EPUB is missing META-INF/container.xml")?;
    let opf_path = attr_value(&container, "full-path").context("EPUB container has no rootfile")?;
    let opf_path = percent_decode(&opf_path)
        .trim_start_matches('/')
        .to_string();
    let opf = read_zip_text(&mut archive, &opf_path)
        .with_context(|| format!("EPUB OPF not found: {opf_path}"))?;
    let base_dir = opf_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default();
    let title = extract_tag_text(&opf, "dc:title").unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".into())
    });
    let author = extract_tag_text(&opf, "dc:creator").unwrap_or_default();
    // manifest id -> href
    let mut manifest: HashMap<String, String> = HashMap::new();
    let mut from = 0usize;
    while let Some(pos) = opf[from..].find("<item") {
        let start = from + pos;
        let after = opf[start + 5..].chars().next();
        if !after.map(|c| c.is_whitespace() || c == '>').unwrap_or(true) {
            from = start + 5;
            continue;
        }
        let Some(end_rel) = opf[start..].find('>') else {
            break;
        };
        let tag = &opf[start..start + end_rel + 1];
        if let (Some(id), Some(href)) = (attr_value(tag, "id"), attr_value(tag, "href")) {
            manifest.insert(id, href);
        }
        from = start + end_rel + 1;
    }
    // spine order
    let mut chapters: Vec<NovelChapter> = Vec::new();
    let mut from = 0usize;
    while let Some(pos) = opf[from..].find("<itemref") {
        let start = from + pos;
        let Some(end_rel) = opf[start..].find('>') else {
            break;
        };
        let tag = &opf[start..start + end_rel + 1];
        if let Some(idref) = attr_value(tag, "idref") {
            if let Some(href) = manifest.get(&idref) {
                let entry_name = zip_path_join(&base_dir, href);
                if let Some(xhtml) = read_zip_text(&mut archive, &entry_name) {
                    let (h, paragraphs) = html_to_content(&xhtml);
                    if !paragraphs.is_empty() {
                        let ctitle = h.unwrap_or_else(|| format!("Chapter {}", chapters.len() + 1));
                        chapters.push(NovelChapter {
                            title: ctitle,
                            paragraphs,
                        });
                    }
                }
            }
        }
        from = start + end_rel + 1;
    }
    if chapters.is_empty() {
        bail!("EPUB has no readable text chapters: {}", path.display());
    }
    Ok(NovelDoc {
        title,
        author,
        chapters,
        source_format: "epub".into(),
    })
}

// ---------------------------------------------------------------------------
// Loaders
// ---------------------------------------------------------------------------

fn text_from_file(path: &Path, markdown: bool) -> Result<Vec<NovelChapter>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let text = decode_text_bytes(&bytes);
    let fallback = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Chapter".into());
    Ok(split_text_chapters(&text, markdown, &fallback))
}

/// Load any supported novel source (epub, txt, md, html/xhtml, or a folder of text files).
pub fn load_novel(input: &Path) -> Result<NovelDoc> {
    if !input.exists() {
        bail!("novel input not found: {}", input.display());
    }
    if input.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(input)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension()
                            .and_then(|x| x.to_str())
                            .map(|s| s.to_lowercase())
                            .as_deref(),
                        Some("txt" | "md" | "markdown" | "html" | "xhtml" | "htm")
                    )
            })
            .collect();
        files.sort_by(|a, b| {
            natural_cmp(
                &a.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                &b.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
            )
        });
        if files.is_empty() {
            bail!("no .txt/.md/.html files found in {}", input.display());
        }
        let mut chapters: Vec<NovelChapter> = Vec::new();
        for f in &files {
            let ext = f
                .extension()
                .and_then(|x| x.to_str())
                .map(|s| s.to_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "txt" => chapters.extend(text_from_file(f, false)?),
                "md" | "markdown" => chapters.extend(text_from_file(f, true)?),
                _ => {
                    let txt = decode_text_bytes(&std::fs::read(f)?);
                    let (h, paras) = html_to_content(&txt);
                    let title = h.unwrap_or_else(|| {
                        f.file_stem()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "Chapter".into())
                    });
                    if !paras.is_empty() {
                        chapters.push(NovelChapter {
                            title,
                            paragraphs: paras,
                        });
                    }
                }
            }
        }
        if chapters.is_empty() {
            bail!("no readable content found in {}", input.display());
        }
        return Ok(NovelDoc {
            title: input
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Untitled".into()),
            author: String::new(),
            chapters,
            source_format: "folder".into(),
        });
    }
    let ext = input
        .extension()
        .and_then(|x| x.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "epub" => parse_epub(input),
        "txt" => {
            let chapters = text_from_file(input, false)?;
            if chapters.is_empty() {
                bail!("no text found in {}", input.display());
            }
            Ok(NovelDoc {
                title: input
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Untitled".into()),
                author: String::new(),
                chapters,
                source_format: "txt".into(),
            })
        }
        "md" | "markdown" => {
            let chapters = text_from_file(input, true)?;
            if chapters.is_empty() {
                bail!("no text found in {}", input.display());
            }
            // a leading "# Book Title" heading is used as the book title
            let raw = decode_text_bytes(&std::fs::read(input)?);
            let h1 = raw
                .lines()
                .find_map(|l| l.trim().strip_prefix("# ").map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty());
            let title = h1.unwrap_or_else(|| {
                input
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Untitled".into())
            });
            Ok(NovelDoc {
                title,
                author: String::new(),
                chapters,
                source_format: "md".into(),
            })
        }
        "html" | "xhtml" | "htm" => {
            let txt = decode_text_bytes(&std::fs::read(input)?);
            let (h, paras) = html_to_content(&txt);
            if paras.is_empty() {
                bail!("no readable text found in {}", input.display());
            }
            let title = h.unwrap_or_else(|| {
                input
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "Untitled".into())
            });
            Ok(NovelDoc {
                title,
                author: String::new(),
                chapters: vec![NovelChapter {
                    title: String::new(),
                    paragraphs: paras,
                }],
                source_format: "html".into(),
            })
        }
        other => bail!(
            "unsupported novel input '.{other}' (supported: epub, txt, md, html/xhtml, or a folder)"
        ),
    }
}

// ---------------------------------------------------------------------------
// Translation
// ---------------------------------------------------------------------------

fn is_divider(p: &str) -> bool {
    let t = p.trim();
    t == "❖" || t == "* * *" || t == "***" || t == "---" || t == "—"
}

fn novel_style_rules(cfg: &Config, bible: &str) -> String {
    let target = cfg.target_language.trim().to_lowercase();
    let mut s = String::new();
    if target.starts_with("fa") {
        let formal = cfg.style.tone.trim().eq_ignore_ascii_case("formal");
        let tone_line = if formal {
            "Use elegant, formal written Persian for narration AND dialogue (natural, not archaic; no slang)."
        } else {
            "Narration should be polished, literary and readable Persian; dialogue must sound natural and match each character's register, age, humor, sarcasm, slang and profanity force (no stiffness, no censorship)."
        };
        s.push_str(&format!(r#"You are KUMO Novel, a senior literary translator of light novels and web novels into fluent Persian (فارسی).
Translate every string in the JSON input array into {target_label}.
Rules:
1. {tone_line}
2. FIDELITY FIRST: translate the full meaning faithfully and idiomatically. Never add events, words or explanations that are not in the source; never drop details, numbers, singular/plural or who-did-what. Meaning may be rephrased naturally but never changed.
3. Jokes, puns, taunts, sarcasm, romantic lines, battle cries and inner monologue must land with the same effect in Persian. Never word-for-word translationese; never summarize, omit, censor or add explanations.
4. REGISTER: narration is polished written Persian. Casual dialogue between friends/allies/teammates uses natural spoken contractions (می‌کنن، شدن، می‌آن، سایه‌هات، بریم، چی شد؟) while formal characters, officials, royals, strangers and formal scenes keep polite written Persian (می‌کنند، شما، بفرمایید). Match the story bible voices.
5. Write clean Persian prose with proper punctuation (، ؛ ؟ ! … «»), correct ZWNJ (نیم‌فاصله) and natural sentence rhythm. Avoid repeating the same verbs/words awkwardly; prefer commas over semicolons in dialogue.
6. Each input item is one paragraph: return exactly one output string per input item, in the same order. Never merge or split items. Preserve dialogue dashes/quotes when present.
7. Game/system/status windows and skills: concise bracket style ([اعلان سیستم]، لول‌آپ، کوئست، پاداش، مهارت، [اثر: ... فعال شد.]) with Persian digits and Latin HP/MP/ranks where appropriate.
8. Names, places, organizations, skills and terms in the glossary MUST be used exactly as given.
9. Follow the story bible strictly for character voices, relationships, jokes, catchphrases and continuity; keep each character's speech consistent across chapters.
10. Return ONLY a valid JSON array of strings with exactly the same length and order as the input array. No markdown fences, no numbering, no commentary.

STYLE EXAMPLES (EN => FA):
- "Don't get cocky, you brat." => "زیادی جو نگیرت، بچه!"
- "If you don't kill them, they'll kill you. That's how this world works." => "اگه تو نکُشیشون، اون‌ها می‌کُشَنَت. دنیا همین‌طوری می‌چرخه."
- "The morning mist clung to the old bridge like a forgotten promise." => "مه صبحگاهی مثل وعده‌ای از یاد رفته به پل قدیمی چنگ انداخته بود."
- "The others are coming right now — we have to move!" => "بقیه همین الان دارن می‌آن؛ باید راه بیفتیم!"
- "My king, another enemy has been defeated." => "پادشاهم، یه دشمن دیگه هم شکست خورد."
- "[EFFECT: PARALYZE HAS BEEN ACTIVATED.]" => "[اثر: فلج فعال شد.]"
"#, target_label = "natural Persian"));
    } else {
        s.push_str(&format!(
            r#"You are KUMO Novel, a senior literary translator. Translate every string in the JSON input array into natural, fluent {} prose. Keep the meaning, voice and tone faithfully; never summarize or add notes. Each input item becomes exactly one output string in the same order. Use glossary terms exactly. Return ONLY a valid JSON array of strings with the same length and order as the input array. No markdown, no commentary.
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

fn novel_history_block(history: &[(String, String)]) -> String {
    if history.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\nRecent paragraphs already translated (keep names, terms, tense and voice consistent):\n",
    );
    let start = history.len().saturating_sub(3);
    for (src, tr) in &history[start..] {
        let s_short: String = src.chars().take(160).collect();
        let t_short: String = tr.chars().take(260).collect();
        s.push_str(&format!("- {s_short} => {t_short}\n"));
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn translate_indices(
    client: &AiClient,
    base_system: &str,
    sources: &[String],
    indices: &[usize],
    history: &[(String, String)],
    lookahead: &[String],
    log: &dyn Fn(&str),
) -> Result<Vec<(usize, String)>> {
    let mut system = format!("{base_system}{}", novel_history_block(history));
    if !lookahead.is_empty() {
        system.push_str(
            "\nNext paragraphs in the book (context only — do NOT translate them now):\n",
        );
        for l in lookahead.iter().take(2) {
            system.push_str(&format!("- {}\n", l.chars().take(240).collect::<String>()));
        }
    }
    let input: Vec<String> = indices.iter().map(|&i| sources[i].clone()).collect();
    let user = serde_json::to_string(&input)?;
    let mut msgs = vec![msg_system(&system), msg_user(&user)];
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..3 {
        match client.chat(&msgs) {
            Ok(content) => match parse_translation_array(&content, indices.len(), indices) {
                Ok(items) => return Ok(items),
                Err(e) => {
                    if attempt < 2 {
                        msgs.push(serde_json::json!({"role": "assistant", "content": content}));
                        msgs.push(msg_user(format!(
                            "That reply was invalid: {e}. Return ONLY the corrected valid JSON array of exactly {} strings in the same order as the input paragraphs, no markdown or commentary.",
                            indices.len()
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
    // A paragraph/response can still fail because a batch is too large for the model's output
    // budget: split the batch in half and retry each half. Single-item failures propagate.
    if indices.len() > 1 {
        let mid = indices.len() / 2;
        log(&format!(
            "novel batch of {} failed; retrying as {} + {}",
            indices.len(),
            mid,
            indices.len() - mid
        ));
        let mut left = translate_indices(
            client,
            base_system,
            sources,
            &indices[..mid],
            history,
            lookahead,
            log,
        )?;
        let right = translate_indices(
            client,
            base_system,
            sources,
            &indices[mid..],
            history,
            lookahead,
            log,
        )?;
        left.extend(right);
        return Ok(left);
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("novel translation failed")))
        .context(format!("translating paragraph {}", indices[0]))
}

fn review_indices(
    client: &AiClient,
    base_system: &str,
    sources: &[String],
    translated: &[(usize, String)],
    cfg: &Config,
) -> Result<Vec<(usize, String)>> {
    let target = cfg.target_language.trim().to_lowercase();
    let lang_name = if target.starts_with("fa") {
        "Persian"
    } else {
        cfg.target_language.trim()
    };
    let ids: Vec<usize> = translated.iter().map(|(i, _)| *i).collect();
    let input: Vec<serde_json::Value> = translated
        .iter()
        .map(|(i, tr)| serde_json::json!({"i": i, "source": sources[*i], "translation": tr}))
        .collect();
    let system = format!(
        "{base_system}\nYou are now the senior {lang_name} literary editor. FIDELITY GUARD: never change meaning, never add events/information, never drop details, numbers, singular/plural or names; if a paragraph is already faithful and readable, leave it unchanged. Polish only stiff/bookish dialogue (use natural spoken contractions for casual speakers, keep formal characters formal), awkward phrasing, rhythm and flow; keep voices, jokes, terms and glossary consistency. Do not add notes. Return ONLY a valid JSON array of strings with exactly the same length and order as the input array."
    );
    let msgs = vec![
        msg_system(&system),
        msg_user(serde_json::to_string(&input)?),
    ];
    let content = client.chat_with(&msgs, 0.25, cfg.ai.max_tokens)?;
    let items = parse_translation_array(&content, ids.len(), &ids)?;
    Ok(items)
}

/// Ultra-quality audit for novels: returns improved text only for paragraphs that still have
/// problems (empty array when everything is already excellent).
fn critique_paragraphs(
    client: &AiClient,
    base_system: &str,
    sources: &[String],
    translations: &[String],
    indices: &[usize],
    cfg: &Config,
    log: &dyn Fn(&str),
) -> Result<Vec<(usize, String)>> {
    let input: Vec<serde_json::Value> = indices
        .iter()
        .map(|&i| serde_json::json!({"i": i, "source": sources[i], "translation": translations[i]}))
        .collect();
    let prompt = format!(
        "{base_system}\nYou are now a ruthless senior Persian literary editor doing a final quality audit. Compare each source paragraph and its Persian translation and find ONLY paragraphs that still need improvement: changed/added/dropped meaning, wrong singular-plural or numbers, mistranslation, lost jokes/idioms, wrong character voice or register (casual dialogue must use natural spoken contractions; formal speakers stay formal), unnatural/stiff Persian, or glossary/story-bible inconsistency. Leave already-excellent paragraphs untouched. For every problematic paragraph return its index \"i\" and your improved Persian text that strictly preserves the original meaning. Return ONLY a JSON array of objects like {{\"i\": 12, \"text\": \"...\"}}. If everything is excellent return []."
    );
    let msgs = vec![
        msg_system(&prompt),
        msg_user(serde_json::to_string(&input)?),
    ];
    let content = client.chat_with(&msgs, 0.25, cfg.ai.max_tokens)?;
    let v = extract_json(&content).unwrap_or(serde_json::Value::Array(Vec::new()));
    let mut changed = Vec::new();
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
                .and_then(|t| t.as_str())
            else {
                continue;
            };
            if indices.contains(&idx) && !text.trim().is_empty() {
                let polished = if cfg.target_language.trim().to_lowercase().starts_with("fa") {
                    polish_fa(text)
                } else {
                    text.trim().to_string()
                };
                if !polished.is_empty() && polished != translations[idx] {
                    changed.push((idx, polished));
                }
            }
        }
    }
    log(&format!(
        "ultra critique: revised {} paragraph(s)",
        changed.len()
    ));
    Ok(changed)
}

/// Targeted QA repair for novel paragraphs; returns indices whose translation changed.
fn repair_paragraphs(
    client: &AiClient,
    base_system: &str,
    sources: &[String],
    translations: &mut [String],
    issues: &[qa::QaIssue],
    cfg: &Config,
) -> Result<Vec<usize>> {
    let mut grouped: std::collections::BTreeMap<usize, Vec<String>> =
        std::collections::BTreeMap::new();
    for is in issues {
        if is.index < sources.len() && !is_divider(&sources[is.index]) {
            grouped
                .entry(is.index)
                .or_default()
                .push(format!("{}: {}", is.kind, is.detail));
        }
    }
    let ids: Vec<usize> = grouped.keys().copied().collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let prompt = format!(
        "{base_system}\nYou are KUMO QA Fixer for novels. Each item gives a source paragraph, its current Persian translation and the exact QA problems found. Rewrite the translation so every listed problem is fixed while preserving the full meaning, literary flow, character voices, jokes, glossary terms and story-bible consistency. Translate/remove leftover English, restore dropped content, tighten overlong passages, and use required glossary terms exactly. Return ONLY a valid JSON array of strings with exactly the same length and order as the input items. No markdown, no commentary."
    );
    let fa_target = cfg.target_language.trim().to_lowercase().starts_with("fa");
    let mut changed = Vec::new();
    for batch in ids.chunks(12) {
        let input: Vec<serde_json::Value> = batch
            .iter()
            .map(|&idx| {
                serde_json::json!({
                    "i": idx,
                    "source": sources[idx],
                    "current": translations[idx],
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
            if idx >= translations.len() || text.trim().is_empty() {
                continue;
            }
            let polished = if fa_target {
                polish_fa(&text)
            } else {
                text.trim().to_string()
            };
            if !polished.is_empty() && polished != translations[idx] {
                translations[idx] = polished;
                changed.push(idx);
            }
        }
    }
    Ok(changed)
}

/// Translate a batch of book/chapter titles in one AI call (with TM + mock support).
fn translate_titles_batch(
    client: Option<&AiClient>,
    titles: &[String],
    cfg: &Config,
    tm: &mut TranslationMemory,
    series: &str,
    mock: bool,
    log: &dyn Fn(&str),
) -> Vec<String> {
    let mut results: Vec<String> = titles.to_vec();
    let mut missing: Vec<usize> = Vec::new();
    for (i, t) in titles.iter().enumerate() {
        let t = t.trim();
        if t.is_empty() {
            results[i] = String::new();
            continue;
        }
        if mock {
            results[i] = mock_translate(t, &cfg.target_language);
            continue;
        }
        let hit = tm
            .lookup(t, &cfg.target_language, "novel-title")
            .or_else(|| tm.lookup_fuzzy(t, &cfg.target_language, "novel-title"));
        if let Some(hit) = hit {
            tm.note_hit(&hit, &cfg.target_language, "novel-title");
            results[i] = hit.translation.clone();
            continue;
        }
        missing.push(i);
    }
    if missing.is_empty() || client.is_none() {
        return results;
    }
    let client = client.unwrap();
    let target = cfg.target_language.trim();
    let system = format!(
        "You are KUMO Novel. Translate each book/chapter title in the JSON array into concise, evocative {target}. Keep chapter numbers and any glossary names exactly; do not add quotes or commentary. Return ONLY a valid JSON array of strings with the same length and order as the input array."
    );
    let input: Vec<String> = missing
        .iter()
        .map(|&i| titles[i].trim().to_string())
        .collect();
    let msgs = vec![
        msg_system(&system),
        msg_user(serde_json::to_string(&input).unwrap_or_default()),
    ];
    let fa_target = cfg.target_language.trim().to_lowercase().starts_with("fa");
    match client
        .chat_with(&msgs, 0.3, 2048.min(cfg.ai.max_tokens))
        .and_then(|c| parse_translation_array(&c, missing.len(), &missing))
    {
        Ok(items) => {
            for (idx, text) in items {
                if idx < titles.len() && !text.trim().is_empty() {
                    let tr = if fa_target {
                        polish_fa(text.trim())
                    } else {
                        text.trim().to_string()
                    };
                    results[idx] = tr.clone();
                    tm.insert(
                        titles[idx].trim(),
                        &tr,
                        "novel-title",
                        &cfg.target_language,
                        series,
                    );
                }
            }
        }
        Err(e) => log(&format!(
            "title translation skipped ({e}); keeping source title(s)"
        )),
    }
    for (i, r) in results.iter_mut().enumerate() {
        if r.trim().is_empty() {
            *r = titles[i].clone();
        }
    }
    results
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedChapter {
    title_source: String,
    title_translated: String,
    paragraphs: Vec<(String, String)>,
}

fn cache_path(cache_dir: &Path, idx: usize) -> PathBuf {
    cache_dir.join(format!("ch-{:04}.json", idx + 1))
}

/// Translate all chapters with TM, glossary, literary prompt, optional review and resumable cache.
#[allow(clippy::too_many_arguments)]
fn translate_doc(
    doc: &NovelDoc,
    cfg: &Config,
    tm: &mut TranslationMemory,
    series: &str,
    mock: bool,
    force: bool,
    cache_dir: &Path,
    bible: &str,
    quality: &str,
    log: &dyn Fn(&str),
) -> Result<(TranslatedDoc, usize, usize, usize)> {
    ensure_dir(cache_dir)?;
    let need_ai = !mock && cfg.ai.api_key.trim().is_empty();
    let client_opt: Option<AiClient> = if mock || need_ai {
        None
    } else {
        Some(AiClient::from_config(cfg, false)?)
    };
    let base_system = novel_style_rules(cfg, bible);
    let quality = normalize_quality(quality);
    let mut translated_chapters: Vec<Pairs> = Vec::new();
    let mut ai_count = 0usize;
    let mut tm_hits = 0usize;
    let mut qa_remaining = 0usize;
    // load caches once for all chapters so titles + paragraphs can be planned in one pass
    let cached_chapters: Vec<Option<CachedChapter>> = (0..doc.chapters.len())
        .map(|ci| {
            let cp = cache_path(cache_dir, ci);
            if !force && cp.is_file() {
                std::fs::read_to_string(&cp)
                    .ok()
                    .and_then(|t| serde_json::from_str::<CachedChapter>(&t).ok())
                    .filter(|c| c.title_source == doc.title)
            } else {
                None
            }
        })
        .collect();
    // gather every title that needs translation and translate them in ONE AI request
    let mut title_reqs: Vec<String> = vec![doc.title.clone()];
    for (ci, chapter) in doc.chapters.iter().enumerate() {
        let cached_ok = cached_chapters[ci]
            .as_ref()
            .map(|c| !c.title_translated.trim().is_empty())
            .unwrap_or(false);
        if !cached_ok && !chapter.title.trim().is_empty() {
            title_reqs.push(chapter.title.clone());
        }
    }
    let mut uniq_titles: Vec<String> = Vec::new();
    for t in &title_reqs {
        if !uniq_titles.iter().any(|x| x == t) {
            uniq_titles.push(t.clone());
        }
    }
    let translated_titles = translate_titles_batch(
        client_opt.as_ref(),
        &uniq_titles,
        cfg,
        tm,
        series,
        mock,
        log,
    );
    let title_tr = |t: &str| -> String {
        uniq_titles
            .iter()
            .position(|x| x == t)
            .map(|i| translated_titles[i].clone())
            .unwrap_or_else(|| t.to_string())
    };
    let doc_title_tr = title_tr(&doc.title);
    let title_final = if doc_title_tr.trim().is_empty() {
        doc.title.clone()
    } else {
        doc_title_tr
    };
    for (ci, chapter) in doc.chapters.iter().enumerate() {
        let cp = cache_path(cache_dir, ci);
        let cached: Option<CachedChapter> = cached_chapters[ci].clone();
        let mut known: HashMap<String, String> = HashMap::new();
        if let Some(c) = &cached {
            for (s, t) in &c.paragraphs {
                if !t.trim().is_empty() {
                    known.insert(s.clone(), t.clone());
                }
            }
        }
        let chapter_title_tr = match &cached {
            Some(c) if !c.title_translated.trim().is_empty() => c.title_translated.clone(),
            _ => {
                if chapter.title.trim().is_empty() {
                    String::new()
                } else {
                    title_tr(&chapter.title)
                }
            }
        };
        let sources: Vec<String> = chapter.paragraphs.clone();
        let mut translations: Vec<String> = vec![String::new(); sources.len()];
        let mut missing: Vec<usize> = Vec::new();
        for (i, src) in sources.iter().enumerate() {
            if is_divider(src) {
                translations[i] = "❖".into();
                continue;
            }
            if let Some(t) = known.get(src) {
                translations[i] = t.clone();
                continue;
            }
            // translation memory (exact then conservative fuzzy)
            let hit = tm
                .lookup(src, &cfg.target_language, "novel")
                .or_else(|| tm.lookup_fuzzy(src, &cfg.target_language, "novel"));
            if let Some(hit) = hit {
                tm.note_hit(&hit, &cfg.target_language, "novel");
                translations[i] = hit.translation.clone();
                tm_hits += 1;
                continue;
            }
            if mock {
                translations[i] = mock_translate(src, &cfg.target_language);
                continue;
            }
            if need_ai {
                bail!(
                    "{}",
                    crate::i18n::tr(crate::i18n::Lang::En, "pipeline.api_missing")
                );
            }
            missing.push(i);
        }
        if !missing.is_empty() {
            let client = client_opt.as_ref().expect("AI client checked above");
            // group into budget-aware batches
            let mut batches: Vec<Vec<usize>> = Vec::new();
            let mut cur: Vec<usize> = Vec::new();
            let mut cur_chars = 0usize;
            for &i in &missing {
                let n = sources[i].chars().count();
                if !cur.is_empty() && (cur.len() >= 14 || cur_chars + n > 5200) {
                    batches.push(std::mem::take(&mut cur));
                    cur_chars = 0;
                }
                cur.push(i);
                cur_chars += n;
            }
            if !cur.is_empty() {
                batches.push(cur);
            }
            let mut history: Vec<(String, String)> = Vec::new();
            let fa_target = cfg.target_language.trim().to_lowercase().starts_with("fa");
            let want_review = cfg.style.review || quality == "high" || quality == "ultra";
            for batch in &batches {
                // next paragraphs after this batch, for continuity (context only)
                let lookahead: Vec<String> = batch
                    .last()
                    .map(|&last| {
                        sources
                            .iter()
                            .enumerate()
                            .skip(last + 1)
                            .filter(|(_, s)| !is_divider(s))
                            .take(2)
                            .map(|(_, s)| s.chars().take(260).collect())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut items = translate_indices(
                    client,
                    &base_system,
                    &sources,
                    batch,
                    &history,
                    &lookahead,
                    log,
                )?;
                if want_review {
                    match review_indices(client, &base_system, &sources, &items, cfg) {
                        Ok(polished) => {
                            let mut by_id: HashMap<usize, String> = polished.into_iter().collect();
                            for (i, tr) in items.iter_mut() {
                                if let Some(p) = by_id.remove(i) {
                                    if !p.trim().is_empty() {
                                        *tr = if fa_target {
                                            polish_fa(&p)
                                        } else {
                                            p.trim().to_string()
                                        };
                                    }
                                }
                            }
                            log(&format!("reviewed {} paragraph(s)", batch.len()));
                        }
                        Err(e) => log(&format!("novel review skipped for a batch: {e}")),
                    }
                }
                if quality == "ultra" {
                    let ids: Vec<usize> = items.iter().map(|(i, _)| *i).collect();
                    let mut snapshot = translations.clone();
                    for (i, t) in &items {
                        if *i < snapshot.len() {
                            snapshot[*i] = t.clone();
                        }
                    }
                    match critique_paragraphs(
                        client,
                        &base_system,
                        &sources,
                        &snapshot,
                        &ids,
                        cfg,
                        log,
                    ) {
                        Ok(revs) => {
                            let mut by_id: HashMap<usize, String> = revs.into_iter().collect();
                            for (i, tr) in items.iter_mut() {
                                if let Some(p) = by_id.remove(i) {
                                    *tr = p;
                                }
                            }
                        }
                        Err(e) => log(&format!("novel ultra critique skipped: {e}")),
                    }
                }
                for (idx, text) in items {
                    if idx >= translations.len() || text.trim().is_empty() {
                        continue;
                    }
                    let text = if fa_target {
                        polish_fa(&text)
                    } else {
                        text.trim().to_string()
                    };
                    translations[idx] = text.clone();
                    let s_short: String = sources[idx].chars().take(160).collect();
                    let t_short: String = text.chars().take(260).collect();
                    history.push((s_short, t_short));
                    while history.len() > 6 {
                        history.remove(0);
                    }
                    ai_count += 1;
                }
                while history.len() > 6 {
                    history.remove(0);
                }
            }
            // QA + targeted repair for the newly translated paragraphs (and any cached lines sharing
            // the chapter), identical in spirit to the manga QA loop.
            let mut touched: Vec<usize> = missing.clone();
            if quality != "fast" {
                let max_rounds = if quality == "ultra" { 2 } else { 1 };
                for round in 0..max_rounds {
                    let probe: Vec<Bubble> = sources
                        .iter()
                        .enumerate()
                        .map(|(i, src)| Bubble {
                            id: Some(i as u32),
                            text: src.clone(),
                            kind: if is_divider(src) {
                                "sfx".into()
                            } else {
                                "speech".into()
                            },
                            bbox: [0.0; 4],
                            translated: Some(translations[i].clone()),
                            skip: false,
                            rotation: 0.0,
                        })
                        .collect();
                    let issues = qa::check_bubbles_with(&probe, cfg, false);
                    if issues.is_empty() {
                        if round == 0 {
                            log(&format!("QA: no issues detected in chapter {}", ci + 1));
                        }
                        break;
                    }
                    log(&format!(
                        "QA round {} (novel chapter {}): {} issue(s) detected ({})",
                        round + 1,
                        ci + 1,
                        issues.len(),
                        qa::summarize(&issues)
                    ));
                    match repair_paragraphs(
                        client,
                        &base_system,
                        &sources,
                        &mut translations,
                        &issues,
                        cfg,
                    ) {
                        Ok(changed) if !changed.is_empty() => {
                            log(&format!(
                                "QA round {}: repaired {} paragraph(s)",
                                round + 1,
                                changed.len()
                            ));
                            touched.extend(changed);
                        }
                        Ok(_) => break,
                        Err(e) => {
                            log(&format!("novel QA repair skipped: {e}"));
                            break;
                        }
                    }
                }
                // final QA count for the report
                let probe: Vec<Bubble> = sources
                    .iter()
                    .enumerate()
                    .map(|(i, src)| Bubble {
                        id: Some(i as u32),
                        text: src.clone(),
                        kind: if is_divider(src) {
                            "sfx".into()
                        } else {
                            "speech".into()
                        },
                        bbox: [0.0; 4],
                        translated: Some(translations[i].clone()),
                        skip: false,
                        rotation: 0.0,
                    })
                    .collect();
                let remaining = qa::check_bubbles_with(&probe, cfg, false).len();
                qa_remaining += remaining;
                if remaining > 0 {
                    log(&format!(
                        "QA: {remaining} issue(s) remain in chapter {} for manual review",
                        ci + 1
                    ));
                }
            }
            // persist final (post-review/QA) text to the translation memory
            touched.sort_unstable();
            touched.dedup();
            for idx in touched {
                if idx < translations.len() && !is_divider(&sources[idx]) {
                    tm.insert(
                        &sources[idx],
                        &translations[idx],
                        "novel",
                        &cfg.target_language,
                        series,
                    );
                }
            }
        }
        // fill any remaining gaps (e.g. mock or empty AI reply) with source text so nothing vanishes
        for (i, t) in translations.iter_mut().enumerate() {
            if t.trim().is_empty() {
                *t = sources[i].clone();
            }
        }
        let cache_obj = CachedChapter {
            title_source: doc.title.clone(),
            title_translated: chapter_title_tr.clone(),
            paragraphs: sources
                .iter()
                .cloned()
                .zip(translations.iter().cloned())
                .collect(),
        };
        write_atomic_str(&cp, &serde_json::to_string_pretty(&cache_obj)?)?;
        tm::save_best_effort(tm);
        log(&format!(
            "novel chapter {}/{} — {} ({} paragraphs)",
            ci + 1,
            doc.chapters.len(),
            chapter.title,
            sources.len()
        ));
        translated_chapters.push(Pairs {
            title_source: chapter.title.clone(),
            title_translated: if chapter_title_tr.trim().is_empty() {
                chapter.title.clone()
            } else {
                chapter_title_tr
            },
            paragraphs: sources.into_iter().zip(translations).collect(),
        });
    }
    Ok((
        TranslatedDoc {
            title: title_final,
            source_title: doc.title.clone(),
            author: doc.author.clone(),
            language: cfg.target_language.clone(),
            chapters: translated_chapters,
        },
        ai_count,
        tm_hits,
        qa_remaining,
    ))
}

// ---------------------------------------------------------------------------
// Typesetting (raster pages for PDF + preview)
// ---------------------------------------------------------------------------

fn to_persian_digits(n: usize) -> String {
    let s = n.to_string();
    s.chars()
        .map(|c| match c {
            '0' => '۰',
            '1' => '۱',
            '2' => '۲',
            '3' => '۳',
            '4' => '۴',
            '5' => '۵',
            '6' => '۶',
            '7' => '۷',
            '8' => '۸',
            '9' => '۹',
            _ => c,
        })
        .collect()
}

fn is_rtl_lang(lang: &str) -> bool {
    let l = lang.trim().to_lowercase();
    l.starts_with("fa")
        || l.starts_with("ar")
        || l.starts_with("he")
        || l.starts_with("ur")
        || l.starts_with("ps")
}

fn draw_hline(img: &mut image::RgbaImage, x0: f32, x1: f32, y: f32, c: [u8; 4]) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let ya = y.round() as i32;
    let xa = x0.round() as i32;
    let xb = x1.round() as i32;
    let a = c[3] as f32 / 255.0;
    for x in xa..xb {
        for dy in -1..=1 {
            let yy = ya + dy;
            if x < 0 || yy < 0 || x >= w || yy >= h {
                continue;
            }
            let p = img.get_pixel_mut(x as u32, yy as u32);
            let wgt = if dy == 0 { a } else { a * 0.45 };
            for k in 0..3 {
                p[k] = (p[k] as f32 * (1.0 - wgt) + c[k] as f32 * wgt).round() as u8;
            }
            p[3] = 255;
        }
    }
}

fn draw_ornament(img: &mut image::RgbaImage, cx: f32, cy: f32, c: [u8; 4]) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let r = 9.0f32;
    for y in (cy - r) as i32..=(cy + r) as i32 {
        for x in (cx - r) as i32..=(cx + r) as i32 {
            let d = (x as f32 - cx).abs() + (y as f32 - cy).abs();
            if d <= r && x >= 0 && y >= 0 && x < w && y < h {
                let p = img.get_pixel_mut(x as u32, y as u32);
                let a = ((1.0 - d / r) * 1.8).clamp(0.0, 1.0);
                for k in 0..3 {
                    p[k] = (p[k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
                }
            }
        }
    }
}

fn make_cover(
    title: &str,
    author: &str,
    cfg: &Config,
    te: &mut TextEngine,
    w: u32,
    h: u32,
    rtl: bool,
) -> image::RgbaImage {
    let mut img = aura_background(w, h);
    for p in img.pixels_mut() {
        p[0] = (p[0] as f32 * 0.78) as u8;
        p[1] = (p[1] as f32 * 0.78) as u8;
        p[2] = (p[2] as f32 * 0.82) as u8;
        p[3] = 255;
    }
    let margin = (w as f32 * 0.11).max(40.0);
    let title_rect = Rect {
        x: margin,
        y: h as f32 * 0.20,
        w: w as f32 - 2.0 * margin,
        h: h as f32 * 0.36,
    };
    let family = if rtl {
        crate::text::FAMILY_NASTALIQ
    } else {
        FAMILY_DISPLAY
    };
    let _ = te.draw_fitted_checked(
        &mut img,
        title,
        title_rect,
        family,
        400,
        [246u8, 248, 255, 255],
        150.0,
        30.0,
        if rtl { 1.95 } else { 1.25 },
        4,
        false,
        None,
    );
    let mut y = h as f32 * 0.60;
    draw_hline(
        &mut img,
        w as f32 / 2.0 - w as f32 * 0.10,
        w as f32 / 2.0 + w as f32 * 0.10,
        y,
        [180, 205, 255, 190],
    );
    y += 36.0;
    if !author.trim().is_empty() {
        let _ = te.draw_fixed(
            &mut img,
            author.trim(),
            w as f32 / 2.0,
            y,
            w as f32 - 2.0 * margin,
            FAMILY_NORMAL,
            400,
            [214u8, 226, 250, 255],
            36.0,
            1.7,
        );
    }
    // bottom brand
    let brand = if cfg.branding.team_name.trim().is_empty() {
        "KUMO".to_string()
    } else {
        cfg.branding.team_name.trim().to_string()
    };
    let mut foot = String::new();
    if rtl {
        foot.push_str("ترجمه با کومو");
        if !cfg.branding.channel.trim().is_empty() {
            foot.push_str(&format!(" • {}", cfg.branding.channel.trim()));
        }
    } else {
        foot.push_str("Translated with KUMO");
        if !cfg.branding.channel.trim().is_empty() {
            foot.push_str(&format!(" • {}", cfg.branding.channel.trim()));
        }
    }
    let foot_y = h as f32 - margin - 54.0;
    te.draw_fixed(
        &mut img,
        &brand,
        w as f32 / 2.0,
        foot_y - 46.0,
        w as f32 - 2.0 * margin,
        FAMILY_DISPLAY,
        400,
        [228u8, 236, 255, 235],
        34.0,
        1.3,
    );
    te.draw_fixed(
        &mut img,
        &foot,
        w as f32 / 2.0,
        foot_y,
        w as f32 - 2.0 * margin,
        FAMILY_NORMAL,
        400,
        [170u8, 190, 230, 220],
        22.0,
        1.6,
    );
    img
}

fn split_at_half(text: &str) -> (String, String) {
    let chars: Vec<char> = text.chars().collect();
    let mid = chars.len() / 2;
    // prefer the whitespace nearest to the middle
    let mut best: Option<usize> = None;
    for delta in 0..mid.min(chars.len() - mid) {
        for idx in [mid + delta, mid.saturating_sub(delta)] {
            if idx > 0 && idx < chars.len() && chars[idx].is_whitespace() {
                best = Some(idx);
                break;
            }
        }
        if best.is_some() {
            break;
        }
    }
    let cut = best.unwrap_or(mid.max(1));
    (
        chars[..cut].iter().collect::<String>().trim().to_string(),
        chars[cut..].iter().collect::<String>().trim().to_string(),
    )
}

/// Render the translated novel into print-ready pages (optional cover + chapter pages).
pub fn render_novel_pages(
    doc: &TranslatedDoc,
    cfg: &Config,
    te: &mut TextEngine,
    log: &dyn Fn(&str),
) -> (Vec<image::RgbaImage>, Vec<(String, usize)>) {
    let w = cfg.novel.page_width.clamp(600, 3000);
    let h = cfg.novel.page_height.clamp(800, 4000);
    let margin = cfg.novel.margin.clamp(30, w.min(h) / 3) as f32;
    let font_size = cfg.novel.font_size.clamp(14.0, 96.0);
    let line_height = cfg.novel.line_height.clamp(1.2, 3.0);
    let rtl = is_rtl_lang(&doc.language);
    let col_x = margin;
    let col_w = w as f32 - 2.0 * margin;
    let top = margin + 10.0;
    let bottom = h as f32 - margin - 34.0;
    let col_h = (bottom - top).max(100.0);
    let paper = [249u8, 246, 239, 255];
    let ink = [28u8, 24, 22, 255];
    let accent = [36u8, 44, 104, 255];
    let muted = [118u8, 112, 102, 255];
    let mut pages: Vec<image::RgbaImage> = Vec::new();
    let mut bookmarks: Vec<(String, usize)> = Vec::new();
    if cfg.novel.cover {
        pages.push(make_cover(&doc.title, &doc.author, cfg, te, w, h, rtl));
    }
    let mut page_no: usize;
    let new_page =
        || -> image::RgbaImage { image::RgbaImage::from_pixel(w, h, image::Rgba(paper)) };
    let draw_footer =
        |img: &mut image::RgbaImage, te: &mut TextEngine, page_no: usize, header: &str| {
            if cfg.novel.page_numbers {
                let n = page_no + 1;
                let label = if rtl {
                    to_persian_digits(n)
                } else {
                    n.to_string()
                };
                let fy = h as f32 - margin * 0.62;
                te.draw_fixed(
                    img,
                    &label,
                    w as f32 / 2.0,
                    fy - 14.0,
                    120.0,
                    FAMILY_NORMAL,
                    400,
                    muted,
                    22.0,
                    1.4,
                );
            }
            if !header.is_empty() {
                // small running chapter title in the top margin (never overlaps the page number)
                let hy = (margin * 0.30).max(14.0);
                te.draw_prose_at(
                    img,
                    header,
                    col_x,
                    hy,
                    col_w,
                    FAMILY_NORMAL,
                    400,
                    muted,
                    17.0,
                    1.4,
                    rtl,
                );
            }
        };

    for (ci, ch) in doc.chapters.iter().enumerate() {
        let mut img = new_page();
        page_no = pages.len();
        let chapter_first_page = page_no;
        let bm_title = if ch.title_translated.trim().is_empty() {
            doc.title.clone()
        } else {
            ch.title_translated.clone()
        };
        bookmarks.push((bm_title, chapter_first_page));
        let mut y = top + 12.0;
        let mut page_has_content = false;
        let running = if ch.title_translated.trim().is_empty() {
            doc.title.clone()
        } else {
            ch.title_translated.clone()
        };
        // small chapter label (skipped when the title already starts with "Chapter"/"فصل")
        let tl = ch.title_translated.trim().to_lowercase();
        let title_has_label = tl.starts_with("فصل")
            || tl.starts_with("chapter")
            || tl.starts_with("part")
            || tl.starts_with("بخش")
            || tl.starts_with("prologue")
            || tl.starts_with("epilogue");
        if !title_has_label || ch.title_translated.trim().is_empty() {
            let label = if rtl {
                format!("فصل {}", to_persian_digits(ci + 1))
            } else {
                format!("Chapter {}", ci + 1)
            };
            y += te.draw_fixed(
                &mut img,
                &label,
                w as f32 / 2.0,
                y,
                col_w,
                FAMILY_DISPLAY,
                400,
                accent,
                32.0,
                1.4,
            );
            y += 12.0;
        }
        let title_text = &ch.title_translated;
        if !title_text.trim().is_empty() {
            let title_size = 52.0f32.min(col_w / 9.0).max(30.0);
            // shrink very long titles by wrapping with a fitted hierarchy
            let th = te.measure_prose(title_text, col_w, FAMILY_NORMAL, 700, title_size, 1.65);
            let size = if th > (h as f32 * 0.26) {
                (title_size * (h as f32 * 0.26) / th).max(26.0)
            } else {
                title_size
            };
            let drawn = te.draw_fixed(
                &mut img,
                title_text,
                w as f32 / 2.0,
                y,
                col_w,
                FAMILY_NORMAL,
                700,
                ink,
                size,
                1.65,
            );
            y += drawn + 18.0;
        }
        draw_hline(
            &mut img,
            w as f32 / 2.0 - 70.0,
            w as f32 / 2.0 + 70.0,
            y,
            [36, 44, 104, 150],
        );
        y += 40.0;
        let mut queue: Vec<String> = Vec::new();
        let finish_page = |img: &mut image::RgbaImage,
                           pages: &mut Vec<image::RgbaImage>,
                           te: &mut TextEngine,
                           page_no: &mut usize,
                           running: &str| {
            let header = if *page_no > chapter_first_page {
                running
            } else {
                ""
            };
            draw_footer(img, te, *page_no, header);
            pages.push(std::mem::replace(img, new_page()));
            *page_no = pages.len();
        };
        for (src, tr) in &ch.paragraphs {
            let _ = src;
            let p = tr.trim();
            if p.is_empty() {
                continue;
            }
            if is_divider(p) {
                if y + 64.0 > bottom {
                    finish_page(&mut img, &mut pages, te, &mut page_no, &running);
                    y = top + 4.0;
                }
                draw_ornament(&mut img, w as f32 / 2.0, y + 24.0, accent);
                y += 62.0;
                page_has_content = true;
                continue;
            }
            queue.push(p.to_string());
            while let Some(text) = queue.pop() {
                let ph = te.measure_prose(&text, col_w, FAMILY_NORMAL, 400, font_size, line_height);
                if ph > col_h && text.chars().count() > 40 {
                    let (a, b) = split_at_half(&text);
                    if !b.is_empty() {
                        queue.push(b);
                    }
                    if !a.is_empty() {
                        queue.push(a);
                    }
                    continue;
                }
                if y + ph > bottom && page_has_content {
                    finish_page(&mut img, &mut pages, te, &mut page_no, &running);
                    y = top + 4.0;
                }
                te.draw_prose_at(
                    &mut img,
                    &text,
                    col_x,
                    y,
                    col_w,
                    FAMILY_NORMAL,
                    400,
                    ink,
                    font_size,
                    line_height,
                    rtl,
                );
                y += ph + font_size * 0.62;
                page_has_content = true;
            }
        }
        draw_footer(
            &mut img,
            te,
            page_no,
            if page_no > chapter_first_page {
                &running
            } else {
                ""
            },
        );
        pages.push(img);
    }
    log(&format!("typeset {} novel page(s)", pages.len()));
    (pages, bookmarks)
}

// ---------------------------------------------------------------------------
// EPUB 3 writer
// ---------------------------------------------------------------------------

fn pseudo_uuid(seed: &str) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.bytes() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let a = (h1 >> 32) as u32;
    let b = (h1 >> 16) as u16;
    let c = ((h1 as u16) & 0x0fff) | 0x4000;
    let d = (((h1.rotate_left(29) >> 48) as u16) & 0x3fff) | 0x8000;
    let e = h1.rotate_left(41) & 0x0000_ffff_ffff_ffff;
    format!("{a:08x}-{b:04x}-{c:04x}-{d:04x}-{e:012x}")
}

/// Build an EPUB 3 file with embedded Vazirmatn fonts, RTL styling, optional cover and nav.
pub fn build_epub(
    path: &Path,
    doc: &TranslatedDoc,
    cover_jpg: Option<&[u8]>,
    log: &dyn Fn(&str),
) -> Result<()> {
    let rtl = is_rtl_lang(&doc.language);
    let lang_code = doc.language.trim().to_lowercase();
    let lang = if lang_code.is_empty() {
        "fa".to_string()
    } else {
        lang_code
            .split(['-', '_'])
            .next()
            .unwrap_or("fa")
            .to_string()
    };
    let tmp = temp_sibling(path);
    if let Some(parent) = tmp.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file =
        std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    // mimetype MUST be the first entry and stored uncompressed
    zip.start_file("mimetype", stored)?;
    zip.write_all(b"application/epub+zip")?;
    zip.start_file("META-INF/container.xml", deflated)?;
    zip.write_all(
        br#"<?xml version="1.0" encoding="utf-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>
"#,
    )?;
    let mut manifest = String::new();
    let mut spine = String::new();
    let mut nav_items = String::new();
    let mut ncx_points = String::new();
    manifest.push_str("    <item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>\n");
    manifest.push_str("    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n");
    manifest.push_str(
        "    <item id=\"ncx\" href=\"toc.ncx\" media-type=\"application/x-dtbncx+xml\"/>\n",
    );
    manifest.push_str(
        "    <item id=\"font-r\" href=\"fonts/Vazirmatn-Regular.ttf\" media-type=\"font/ttf\"/>\n",
    );
    manifest.push_str(
        "    <item id=\"font-b\" href=\"fonts/Vazirmatn-Bold.ttf\" media-type=\"font/ttf\"/>\n",
    );
    zip.start_file("OEBPS/fonts/Vazirmatn-Regular.ttf", stored)?;
    zip.write_all(FONT_VAZIR_REGULAR)?;
    zip.start_file("OEBPS/fonts/Vazirmatn-Bold.ttf", stored)?;
    zip.write_all(FONT_VAZIR_BOLD)?;
    let css = r#"@font-face{font-family:"KUMO Vazir";src:url("fonts/Vazirmatn-Regular.ttf");font-weight:400;}
@font-face{font-family:"KUMO Vazir";src:url("fonts/Vazirmatn-Bold.ttf");font-weight:700;}
html,body{margin:0;padding:0;}
body{font-family:"KUMO Vazir","Vazirmatn",serif;line-height:1.95;font-size:1em;padding:1.1em 1.2em;color:#1c1816;background:#faf7f0;}
body.rtl{direction:rtl;text-align:right;}
body.ltr{direction:ltr;text-align:left;}
h1{font-size:1.55em;font-weight:700;text-align:center;margin:1.1em 0 1.4em;line-height:1.6;color:#242c68;page-break-after:avoid;}
p{text-align:justify;text-justify:inter-word;margin:0 0 0.85em;text-indent:1.4em;}
p.first{text-indent:0;}
hr.orn{border:0;text-align:center;margin:1.2em 0;color:#5a627f;}
hr.orn:after{content:"❖";font-size:0.9em;}
nav ol{list-style:none;padding:0;} nav li{margin:0.45em 0;}
a{color:#242c68;text-decoration:none;}
"#;
    zip.start_file("OEBPS/style.css", deflated)?;
    zip.write_all(css.as_bytes())?;
    let mut spine_extra = String::new();
    if let Some(cover) = cover_jpg {
        zip.start_file("OEBPS/cover.jpg", stored)?;
        zip.write_all(cover)?;
        manifest.push_str("    <item id=\"cover-image\" href=\"cover.jpg\" media-type=\"image/jpeg\" properties=\"cover-image\"/>\n");
        manifest.push_str(
            "    <item id=\"cover\" href=\"cover.xhtml\" media-type=\"application/xhtml+xml\"/>\n",
        );
        let cover_xhtml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"{lang}\" lang=\"{lang}\" dir=\"{dir}\">\n<head><title>{t}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/><style>body{{margin:0;padding:0;text-align:center;background:#05070f;}}img{{max-width:100%;max-height:100vh;}}</style></head>\n<body><div><img src=\"cover.jpg\" alt=\"{t}\"/></div></body>\n</html>\n",
            t = html_escape(&doc.title),
            dir = if rtl { "rtl" } else { "ltr" }
        );
        zip.start_file("OEBPS/cover.xhtml", deflated)?;
        zip.write_all(cover_xhtml.as_bytes())?;
        spine_extra.push_str("    <itemref idref=\"cover\"/>\n");
    }
    for (ci, ch) in doc.chapters.iter().enumerate() {
        let id = format!("ch{:03}", ci + 1);
        let href = format!("{id}.xhtml");
        let title = if ch.title_translated.trim().is_empty() {
            format!("{} {}", if rtl { "فصل" } else { "Chapter" }, ci + 1)
        } else {
            ch.title_translated.clone()
        };
        let mut body = String::new();
        let mut first_p = true;
        for (_, tr) in &ch.paragraphs {
            let p = tr.trim();
            if p.is_empty() {
                continue;
            }
            if is_divider(p) {
                body.push_str("<hr class=\"orn\"/>\n");
                first_p = true;
                continue;
            }
            let cls = if first_p { " class=\"first\"" } else { "" };
            // preserve intentional line breaks inside a paragraph as <br/>
            let safe = html_escape(p).replace('\n', "<br/>");
            body.push_str(&format!("<p{cls}>{safe}</p>\n"));
            first_p = false;
        }
        let xhtml = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"{lang}\" lang=\"{lang}\" dir=\"{dir}\">\n<head><title>{t} — {bt}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body class=\"{cls}\"><section class=\"chapter\">\n<h1>{t}</h1>\n{body}</section></body>\n</html>\n",
            t = html_escape(&title),
            bt = html_escape(&doc.title),
            dir = if rtl { "rtl" } else { "ltr" },
            cls = if rtl { "rtl" } else { "ltr" }
        );
        zip.start_file(format!("OEBPS/{href}"), deflated)?;
        zip.write_all(xhtml.as_bytes())?;
        manifest.push_str(&format!(
            "    <item id=\"{id}\" href=\"{href}\" media-type=\"application/xhtml+xml\"/>\n"
        ));
        spine.push_str(&format!("    <itemref idref=\"{id}\"/>\n"));
        nav_items.push_str(&format!(
            "      <li><a href=\"{href}\">{t}</a></li>\n",
            t = html_escape(&title)
        ));
        ncx_points.push_str(&format!(
            "    <navPoint id=\"np{id}\" playOrder=\"{order}\"><navLabel><text>{t}</text></navLabel><content src=\"{href}\"/></navPoint>\n",
            order = ci + 1,
            t = html_escape(&title)
        ));
    }
    if doc.chapters.is_empty() {
        bail!("cannot build EPUB with no chapters");
    }
    let nav = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" xml:lang=\"{lang}\" lang=\"{lang}\" dir=\"{dir}\">\n<head><title>{t}</title><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body class=\"{cls}\"><nav epub:type=\"toc\" id=\"toc\"><h1>{t}</h1><ol>\n{items}</ol></nav></body>\n</html>\n",
        lang = lang,
        dir = if rtl { "rtl" } else { "ltr" },
        cls = if rtl { "rtl" } else { "ltr" },
        t = html_escape(&doc.title),
        items = nav_items
    );
    zip.start_file("OEBPS/nav.xhtml", deflated)?;
    zip.write_all(nav.as_bytes())?;
    let ncx = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ncx xmlns=\"http://www.daisy.org/z3986/2005/ncx/\" version=\"2005-1\" xml:lang=\"{lang}\">\n  <head>\n    <meta name=\"dtb:uid\" content=\"{uuid}\"/>\n    <meta name=\"dtb:depth\" content=\"1\"/>\n    <meta name=\"dtb:totalPageCount\" content=\"0\"/>\n    <meta name=\"dtb:maxPageNumber\" content=\"0\"/>\n  </head>\n  <docTitle><text>{t}</text></docTitle>\n  <navMap>\n{points}  </navMap>\n</ncx>\n",
        lang = lang,
        uuid = pseudo_uuid(&format!("{}:{}", doc.title, doc.source_title)),
        t = html_escape(&doc.title),
        points = ncx_points
    );
    zip.start_file("OEBPS/toc.ncx", deflated)?;
    zip.write_all(ncx.as_bytes())?;
    let modified = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    let creator = if doc.author.trim().is_empty() {
        String::new()
    } else {
        format!(
            "    <dc:creator>{}</dc:creator>\n",
            html_escape(doc.author.trim())
        )
    };
    let opf = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"bookid\" xml:lang=\"{lang}\" dir=\"{dir}\">\n  <metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\n    <dc:identifier id=\"bookid\">urn:uuid:{uuid}</dc:identifier>\n    <dc:title>{title}</dc:title>\n{creator}    <dc:language>{lang}</dc:language>\n    <meta property=\"dcterms:modified\">{modified}</meta>\n  </metadata>\n  <manifest>\n{manifest}  </manifest>\n  <spine toc=\"ncx\">\n{spine_extra}{spine}  </spine>\n</package>\n",
        lang = lang,
        dir = if rtl { "rtl" } else { "ltr" },
        uuid = pseudo_uuid(&format!("{}:{}", doc.title, doc.source_title)),
        title = html_escape(&doc.title),
        creator = creator,
        modified = modified,
        manifest = manifest,
        spine_extra = spine_extra,
        spine = spine
    );
    zip.start_file("OEBPS/content.opf", deflated)?;
    zip.write_all(opf.as_bytes())?;
    zip.finish().context("finishing EPUB zip")?;
    commit_tmp(&tmp, path)?;
    log(&format!("wrote EPUB: {}", path.display()));
    Ok(())
}

// ---------------------------------------------------------------------------
// Markdown / TXT exports
// ---------------------------------------------------------------------------

fn export_markdown(doc: &TranslatedDoc) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", doc.title.trim()));
    if !doc.author.trim().is_empty() {
        out.push_str(&format!("> {}\n\n", doc.author.trim()));
    }
    for ch in &doc.chapters {
        if !ch.title_translated.trim().is_empty() {
            out.push_str(&format!("## {}\n\n", ch.title_translated.trim()));
        }
        for (_, tr) in &ch.paragraphs {
            let p = tr.trim();
            if p.is_empty() {
                continue;
            }
            if is_divider(p) {
                out.push_str("* * *\n\n");
            } else {
                out.push_str(p);
                out.push_str("\n\n");
            }
        }
    }
    out
}

fn export_txt(doc: &TranslatedDoc) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}\n", doc.title.trim()));
    if !doc.author.trim().is_empty() {
        out.push_str(&format!("{}\n", doc.author.trim()));
    }
    out.push('\n');
    for ch in &doc.chapters {
        if !ch.title_translated.trim().is_empty() {
            out.push_str(&format!("\n{}\n\n", ch.title_translated.trim()));
        }
        for (_, tr) in &ch.paragraphs {
            let p = tr.trim();
            if p.is_empty() {
                continue;
            }
            if is_divider(p) {
                out.push_str("* * *\n\n");
            } else {
                out.push_str(p);
                out.push_str("\n\n");
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

fn append_novel_history(rec: &NovelRecord) {
    let path = Config::home_path("novel-history.jsonl");
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    if let Ok(line) = serde_json::to_string(rec) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[allow(dead_code)]
pub fn load_novel_history() -> Vec<NovelRecord> {
    let path = Config::home_path("novel-history.jsonl");
    let Ok(txt) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    txt.lines()
        .filter_map(|l| serde_json::from_str::<NovelRecord>(l.trim()).ok())
        .collect()
}

pub fn default_novel_output(input: &Path) -> PathBuf {
    let parent = input.parent().unwrap_or(Path::new(".")).to_path_buf();
    let parent = if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent
    };
    let stem = if input.is_dir() {
        input
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "novel".into())
    } else {
        input
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "novel".into())
    };
    parent.join(format!("{stem}-kumo-fa"))
}

// ---------------------------------------------------------------------------
// Pipeline entry points
// ---------------------------------------------------------------------------

pub fn run_novel_with_log(
    cfg: &Config,
    opts: NovelOptions,
    log: &dyn Fn(&str),
) -> Result<NovelRecord> {
    let started = Instant::now();
    let input = opts.input.clone();
    if !input.exists() {
        bail!("novel input not found: {}", input.display());
    }
    let formats = normalize_novel_formats(opts.formats.as_deref().unwrap_or(&cfg.novel.formats))?;
    let out_dir = opts
        .output
        .clone()
        .unwrap_or_else(|| default_novel_output(&input));
    ensure_dir(&out_dir)?;
    let mut doc = load_novel(&input)?;
    if let Some(t) = &opts.title {
        if !t.trim().is_empty() {
            doc.title = t.trim().to_string();
        }
    }
    if let Some(a) = &opts.author {
        if !a.trim().is_empty() {
            doc.author = a.trim().to_string();
        }
    }
    if doc.author.trim().is_empty() && !cfg.novel.author.trim().is_empty() {
        doc.author = cfg.novel.author.trim().to_string();
    }
    let total_paras: usize = doc.chapters.iter().map(|c| c.paragraphs.len()).sum();
    log(&format!(
        "novel: {} — {} chapter(s), {} paragraph(s) [{}] → formats: {}",
        doc.title,
        doc.chapters.len(),
        total_paras,
        doc.source_format,
        formats.join(", ")
    ));
    // per-series glossary + story bible (auto-discovered like manga translation)
    let mut cfg = cfg.clone();
    if let Some(q) = &opts.quality {
        cfg.style.quality = q.clone();
    }
    let quality_mode = normalize_quality(&cfg.style.quality).to_string();
    let mut glossary_path_used = String::new();
    let mut glossary_series = String::new();
    if let Some(gp) = glossary::find_glossary(&input, Some(&out_dir), opts.glossary.as_deref()) {
        if !gp.is_file() {
            bail!("glossary file not found: {}", gp.display());
        }
        let g = GlossaryFile::load(&gp).context("loading series glossary")?;
        glossary_series = g.series.clone();
        glossary::merge_into_config(&mut cfg, &g);
        log(&format!(
            "glossary: {} ({} terms)",
            gp.display(),
            g.terms.len()
        ));
        glossary_path_used = gp.display().to_string();
    }
    if let Some(tone) = &opts.tone {
        if !tone.trim().is_empty() {
            cfg.style.tone = tone.trim().to_lowercase();
        }
    }
    let mut bible = String::new();
    if let Some(bp) = glossary::find_bible(&input, Some(&out_dir), opts.bible.as_deref()) {
        if !bp.is_file() {
            bail!("story bible file not found: {}", bp.display());
        }
        let text = std::fs::read_to_string(&bp)
            .with_context(|| format!("reading story bible {}", bp.display()))?;
        if !text.trim().is_empty() {
            let chars = text.chars().count();
            bible = text.chars().take(12_000).collect();
            log(&format!("story bible: {} ({chars} chars)", bp.display()));
        }
    }
    let series = opts
        .series
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if glossary_series.trim().is_empty() {
                None
            } else {
                Some(glossary_series.clone())
            }
        })
        .unwrap_or_else(|| doc.title.clone());
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .or_else(|| input.file_name().map(|s| s.to_string_lossy().to_string()))
        .unwrap_or_else(|| "novel".into());

    let mut tm = TranslationMemory::open_default();
    if !tm.is_empty() {
        log(&format!("translation memory loaded: {} entries", tm.len()));
    }
    let cache_dir = out_dir.join("_cache").join("novel");
    let (tdoc, ai_count, tm_hits, qa_remaining) = translate_doc(
        &doc,
        &cfg,
        &mut tm,
        &series,
        opts.mock,
        opts.force,
        &cache_dir,
        &bible,
        &quality_mode,
        log,
    )?;
    log(&format!(
        "novel translated: {} new AI paragraph(s), {} from memory, {} QA issue(s) left ({} total, quality {})",
        ai_count, tm_hits, qa_remaining, total_paras, quality_mode
    ));
    let mut te = TextEngine::new();
    let mut record = NovelRecord {
        timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        title: tdoc.title.clone(),
        source: input.display().to_string(),
        target_language: cfg.target_language.clone(),
        chapters: doc.chapters.len(),
        paragraphs: total_paras,
        translated: ai_count,
        tm_hits,
        pages: 0,
        duration_secs: 0.0,
        glossary: glossary_path_used,
        formats: formats.clone(),
        quality_mode: quality_mode.clone(),
        qa_remaining,
        pdf: String::new(),
        epub: String::new(),
        md: String::new(),
        txt: String::new(),
    };
    let need_pages = formats.iter().any(|f| f == "pdf" || f == "pages");
    let mut rendered_pages: Vec<image::RgbaImage> = Vec::new();
    let mut pdf_bookmarks: Vec<(String, usize)> = Vec::new();
    if need_pages {
        let (pages, marks) = render_novel_pages(&tdoc, &cfg, &mut te, log);
        rendered_pages = pages;
        pdf_bookmarks = marks;
        record.pages = rendered_pages.len();
    }
    let quality = cfg.novel.quality.clamp(40, 100);
    let encoded_pages: Vec<JpegPage> = if need_pages {
        let mut v = Vec::with_capacity(rendered_pages.len());
        for img in &rendered_pages {
            v.push(encode_jpeg(img, quality)?);
        }
        v
    } else {
        Vec::new()
    };
    if formats.iter().any(|f| f == "pages") {
        let pages_dir = out_dir.join("pages");
        ensure_dir(&pages_dir)?;
        clear_old_pages(&pages_dir);
        for (i, jp) in encoded_pages.iter().enumerate() {
            write_atomic(&pages_dir.join(format!("{:03}.jpg", i + 1)), &jp.jpeg)?;
        }
        log(&format!("novel pages: {}", pages_dir.display()));
    }
    if formats.iter().any(|f| f == "pdf") {
        let pdf_path = out_dir.join(format!("{stem}-fa.pdf"));
        let refs: Vec<&JpegPage> = encoded_pages.iter().collect();
        // A4 width 595pt (height scales proportionally to 842pt for 1240x1754 pages)
        write_pdf_refs_bookmarks(&pdf_path, &refs, &tdoc.title, 595.0, &pdf_bookmarks)?;
        record.pdf = pdf_path.display().to_string();
        log(&format!("wrote PDF: {}", pdf_path.display()));
    }
    if formats.iter().any(|f| f == "md") {
        let md_path = out_dir.join(format!("{stem}-fa.md"));
        write_atomic_str(&md_path, &export_markdown(&tdoc))?;
        record.md = md_path.display().to_string();
        log(&format!("wrote Markdown: {}", md_path.display()));
    }
    if formats.iter().any(|f| f == "txt") {
        let txt_path = out_dir.join(format!("{stem}-fa.txt"));
        write_atomic_str(&txt_path, &export_txt(&tdoc))?;
        record.txt = txt_path.display().to_string();
        log(&format!("wrote text: {}", txt_path.display()));
    }
    if formats.iter().any(|f| f == "epub") {
        let epub_path = out_dir.join(format!("{stem}-fa.epub"));
        let cover_jpg: Option<Vec<u8>> = if cfg.novel.cover {
            let cover = make_cover(
                &tdoc.title,
                &tdoc.author,
                &cfg,
                &mut te,
                cfg.novel.page_width.clamp(600, 3000),
                cfg.novel.page_height.clamp(800, 4000),
                is_rtl_lang(&tdoc.language),
            );
            Some(encode_jpeg(&cover, quality)?.jpeg)
        } else {
            None
        };
        build_epub(&epub_path, &tdoc, cover_jpg.as_deref(), log)?;
        record.epub = epub_path.display().to_string();
    }
    tm::save_best_effort(&mut tm);
    let elapsed = started.elapsed().as_secs_f64();
    record.duration_secs = (elapsed * 10.0).round() / 10.0;
    let _ = write_atomic_str(
        &out_dir.join("novel-report.json"),
        &serde_json::to_string_pretty(&record)?,
    );
    append_novel_history(&record);
    log(&format!(
        "novel finished: {} chapter(s), {} paragraph(s), {} page(s) in {:.1}s → {}",
        record.chapters,
        record.paragraphs,
        record.pages,
        elapsed,
        out_dir.display()
    ));
    Ok(record)
}

/// CLI wrapper for novel translation (human logs or JSON report on stdout).
pub fn run_novel(cfg: &Config, opts: NovelOptions) -> Result<()> {
    if opts.json {
        let log = |m: &str| eprintln!("[kumo] {m}");
        let rec = run_novel_with_log(cfg, opts, &log)?;
        println!("{}", serde_json::to_string_pretty(&rec)?);
    } else {
        let log = |m: &str| println!("[kumo] {m}");
        run_novel_with_log(cfg, opts, &log)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_splitting_txt_and_markdown() {
        let txt = "Chapter 1: The Beginning\n\nFirst paragraph line one\nline two.\n\nSecond paragraph.\n\n* * *\n\nThird paragraph.\n\nChapter 2 — Rising\n\nNew chapter text.\n";
        let chs = split_text_chapters(txt, false, "Book");
        assert_eq!(chs.len(), 2);
        assert_eq!(chs[0].title, "Chapter 1: The Beginning");
        assert_eq!(chs[0].paragraphs[0], "First paragraph line one line two.");
        assert!(chs[0].paragraphs.contains(&"❖".to_string()));
        assert_eq!(chs[1].title, "Chapter 2 — Rising");
        let md = "# My Book\n\n## Chapter One\n\nHello **world** and [link](http://x).\n\n> Quoted line.\n\n## Chapter Two\n\nMore text.\n";
        let chs2 = split_text_chapters(md, true, "Book");
        assert_eq!(chs2.len(), 2, "{chs2:?}");
        assert_eq!(chs2[0].title, "Chapter One");
        assert_eq!(chs2[0].paragraphs[0], "Hello world and link.");
        assert_eq!(chs2[0].paragraphs[1], "Quoted line.");
        assert_eq!(chs2[1].title, "Chapter Two");
    }

    #[test]
    fn html_entities_and_paragraphs() {
        let html = r#"<html><head><title>Ignored</title><style>p{color:red}</style></head><body><h1>Chapter 1 &amp; Start</h1><p>Hello&nbsp;<b>world</b> &mdash; it&#39;s fine.</p><script>alert(1)</script><p>Second &lt;paragraph&gt;.</p></body></html>"#;
        let (title, paras) = html_to_content(html);
        assert_eq!(title.as_deref(), Some("Chapter 1 & Start"));
        assert_eq!(paras.len(), 2, "{paras:?}");
        assert_eq!(paras[0], "Hello world — it's fine.");
        assert_eq!(paras[1], "Second <paragraph>.");
    }

    #[test]
    fn long_paragraphs_are_split() {
        let text = "This is a sentence. ".repeat(120);
        let parts = split_long_paragraph(&text, 300);
        assert!(parts.len() > 3);
        assert!(parts.iter().all(|p| p.chars().count() <= 300));
        let joined = parts.join(" ");
        assert!(joined.contains("This is a sentence."));
    }

    #[test]
    fn epub_roundtrip_and_mimetype_first() {
        let dir = std::env::temp_dir().join(format!("kumo-novel-epub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = TranslatedDoc {
            title: "رمان آزمایشی".into(),
            source_title: "Test Novel".into(),
            author: "نویسنده".into(),
            language: "fa".into(),
            chapters: vec![
                Pairs {
                    title_source: "Chapter 1".into(),
                    title_translated: "فصل ۱".into(),
                    paragraphs: vec![
                        ("Hello world.".into(), "سلام دنیا.".into()),
                        ("Second paragraph.".into(), "پاراگراف دوم.".into()),
                    ],
                },
                Pairs {
                    title_source: "Chapter 2".into(),
                    title_translated: "فصل ۲".into(),
                    paragraphs: vec![("More text.".into(), "متن بیشتر.".into())],
                },
            ],
        };
        let path = dir.join("book.epub");
        build_epub(&path, &doc, None, &|_| {}).unwrap();
        {
            let f = std::fs::File::open(&path).unwrap();
            let mut z = zip::ZipArchive::new(f).unwrap();
            assert_eq!(z.by_index(0).unwrap().name(), "mimetype");
            assert!(z.by_name("OEBPS/content.opf").is_ok());
            assert!(z.by_name("OEBPS/fonts/Vazirmatn-Regular.ttf").is_ok());
            let mut mt = String::new();
            z.by_name("mimetype")
                .unwrap()
                .read_to_string(&mut mt)
                .unwrap();
            assert_eq!(mt, "application/epub+zip");
        }
        let parsed = load_novel(&path).unwrap();
        assert_eq!(parsed.title, "رمان آزمایشی");
        assert_eq!(parsed.author, "نویسنده");
        assert_eq!(parsed.chapters.len(), 2);
        assert_eq!(parsed.chapters[0].title, "فصل ۱");
        assert!(parsed.chapters[0].paragraphs[0].contains("سلام دنیا"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_novel_pipeline_outputs() {
        let dir = std::env::temp_dir().join(format!("kumo-novel-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("story.md");
        std::fs::write(
            &src,
            "# The Test Story\n\n## Chapter 1: Awake\n\nHello! Welcome to KUMO.\n\nThis is the second paragraph of the story.\n\n* * *\n\nThird paragraph after a scene break.\n\n## Chapter 2: Sleep\n\nYour turn!\n",
        )
        .unwrap();
        let cfg = Config::default();
        let out = dir.join("out");
        let opts = NovelOptions {
            input: src,
            output: Some(out.clone()),
            formats: Some(vec!["pdf,epub,md,txt,pages".into()]),
            mock: true,
            force: false,
            glossary: None,
            series: None,
            title: None,
            author: Some("Tester".into()),
            tone: None,
            json: false,
            quality: Some("fast".into()),
            bible: None,
        };
        let rec = run_novel_with_log(&cfg, opts, &|_| {}).unwrap();
        assert_eq!(rec.chapters, 2);
        assert!(rec.pages >= 2, "pages: {}", rec.pages);
        assert!(out.join("story-fa.pdf").is_file());
        assert!(out.join("story-fa.epub").is_file());
        assert!(out.join("story-fa.md").is_file());
        assert!(out.join("story-fa.txt").is_file());
        assert!(out.join("novel-report.json").is_file());
        assert!(out.join("pages/001.jpg").is_file());
        let pdf = std::fs::read(out.join("story-fa.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let md = std::fs::read_to_string(out.join("story-fa.md")).unwrap();
        assert!(
            md.contains("سلام! به کومو خوش اومدی."),
            "mock translation should be used: {md}"
        );
        assert!(md.contains("Test Story"));
        // EPUB must be readable again by our parser
        let epub = load_novel(&out.join("story-fa.epub")).unwrap();
        assert_eq!(epub.chapters.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
