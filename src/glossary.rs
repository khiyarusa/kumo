//! Per-series glossary files (`glossary.toml`): names, places, skills and extra style rules.
//!
//! KUMO discovers `glossary.toml` next to the chapter (walking up to 3 folders) or at the
//! output folder, merges it into the active translation style, and can build one with AI.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::util::{collapse_ws, write_atomic_str};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlossaryFile {
    #[serde(default)]
    pub series: String,
    #[serde(default)]
    pub extra_rules: Vec<String>,
    #[serde(default)]
    pub terms: BTreeMap<String, String>,
}

pub const GLOSSARY_HEADER: &str = "# KUMO series glossary — names, places, skills and style rules\n# Edit by hand or run: kumo glossary add \"Source Name\" \"نام فارسی\"\n";

impl GlossaryFile {
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let g: GlossaryFile = toml::from_str(&text)
            .with_context(|| format!("parsing glossary {}", path.display()))?;
        Ok(g)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self).context("serialising glossary")?;
        write_atomic_str(path, &format!("{GLOSSARY_HEADER}{body}"))?;
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.terms.is_empty() && self.extra_rules.is_empty()
    }
}

/// Locate the glossary for a chapter: explicit flag, then `glossary.toml` in the chapter folder,
/// up to 3 parent folders (series root), then the output folder.
pub fn find_glossary(
    input: &Path,
    output: Option<&Path>,
    explicit: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    let base: PathBuf = if input.is_dir() {
        input.to_path_buf()
    } else {
        input
            .parent()
            .map(|p| {
                if p.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    p.to_path_buf()
                }
            })
            .unwrap_or_else(|| PathBuf::from("."))
    };
    for anc in base.ancestors().take(4) {
        let cand = anc.join("glossary.toml");
        if cand.is_file() {
            return Some(cand);
        }
    }
    if let Some(out) = output {
        let cand = out.join("glossary.toml");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

/// Merge glossary entries into the runtime config (file terms override config terms for the series).
pub fn merge_into_config(cfg: &mut Config, g: &GlossaryFile) {
    for (k, v) in &g.terms {
        cfg.style.glossary.insert(k.clone(), v.clone());
    }
    for r in &g.extra_rules {
        let r = r.trim();
        if !r.is_empty() && !cfg.style.extra_rules.iter().any(|x| x.trim() == r) {
            cfg.style.extra_rules.push(r.to_string());
        }
    }
}

/// Extract a glossary from chapter source lines using the configured chat model.
pub fn extract_from_texts(
    cfg: &Config,
    lines: &[String],
    existing: &GlossaryFile,
    series: &str,
) -> Result<GlossaryFile> {
    let client = AiClient::from_config(cfg, false)?;
    let mut corpus = String::new();
    for l in lines.iter().take(500) {
        let l = collapse_ws(l);
        if l.is_empty() {
            continue;
        }
        corpus.push_str(&l.chars().take(240).collect::<String>());
        corpus.push('\n');
        if corpus.len() > 18_000 {
            break;
        }
    }
    if corpus.trim().is_empty() {
        bail!("no source text found to build a glossary from");
    }
    let target = cfg.target_language.trim();
    let mut existing_txt = String::new();
    for (k, v) in &existing.terms {
        existing_txt.push_str(&format!("{k} => {v}\n"));
    }
    let system = format!(
        r#"You are KUMO Glossary, a senior manga/manhwa translation editor building a series bible.
From the chapter lines below, extract a high-confidence glossary into {target} (Persian if "fa"):
- Character names, nicknames, places, organizations, guilds, ranks, skills, items, titles and recurring world terms.
- Use the natural, most common Persian scanlation rendering for each; be consistent with existing entries.
- Do NOT include generic words (guy, magic, sword, level, skill, attack, king, etc.), sentence fragments or translations of whole lines.
- Also write 0-6 short extra_rules for this series (style/register guidance such as formality/pronoun choices, how system windows read, how to render -shi/-nim endings). Rules must be style guidance, NOT literal translations or locked awkward forms; prefer natural spoken Persian forms for forms of address («پادشاهم»، «هیونگ‌نیم»).
- Keep the JSON compact: at most 60 terms, short strings, no extra fields.
Return ONLY valid JSON:
{{"terms":{{"Source Name":"نام فارسی","Second Term":"..."}},"extra_rules":["rule one","rule two"]}}
Existing glossary (keep these unless clearly wrong):
{existing_txt}"#
    );
    let mut msgs = vec![
        msg_system(&system),
        msg_user(format!("Series: {series}\n\nChapter lines:\n{corpus}")),
    ];
    let budget = cfg.ai.max_tokens.max(4096);
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..2 {
        match client
            .chat_with(&msgs, 0.2, budget)
            .and_then(|c| extract_json(&c).map(|v| (c, v)))
        {
            Ok((_, v)) => return Ok(glossary_from_json(&v, existing, series)),
            Err(e) => {
                last_err = Some(e);
                if attempt == 0 {
                    msgs.push(msg_user(
                        "Your previous reply was invalid or cut off. Return ONLY a compact valid JSON object (at most 60 terms, short strings), no markdown or commentary.",
                    ));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("glossary extraction failed")))
}

/// Parse the AI JSON (object with terms/extra_rules, or an array of {source,target}) safely.
pub fn glossary_from_json(v: &Value, existing: &GlossaryFile, series: &str) -> GlossaryFile {
    let mut g = GlossaryFile {
        series: existing.series.clone(),
        extra_rules: existing.extra_rules.clone(),
        terms: existing.terms.clone(),
    };
    if g.series.is_empty() {
        g.series = series.to_string();
    }
    if let Some(obj) = v.get("terms").and_then(|t| t.as_object()) {
        for (k, val) in obj {
            let Some(dst) = val.as_str() else { continue };
            let src = collapse_ws(k);
            let dst = collapse_ws(dst);
            if src.is_empty()
                || dst.is_empty()
                || src.chars().count() > 80
                || dst.chars().count() > 80
            {
                continue;
            }
            if src.chars().count() < 2 {
                continue;
            }
            g.terms.insert(src, dst);
            if g.terms.len() > 200 {
                break;
            }
        }
    } else if let Some(arr) = v.as_array() {
        for item in arr {
            let src = item
                .get("source")
                .or_else(|| item.get("src"))
                .or_else(|| item.get("from"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let dst = item
                .get("target")
                .or_else(|| item.get("translation"))
                .or_else(|| item.get("to"))
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let (src, dst) = (collapse_ws(src), collapse_ws(dst));
            if !src.is_empty() && !dst.is_empty() {
                g.terms.insert(src, dst);
            }
        }
    }
    if let Some(rules) = v.get("extra_rules").and_then(|r| r.as_array()) {
        for r in rules {
            if let Some(s) = r.as_str() {
                let s = collapse_ws(s);
                if !s.is_empty()
                    && s.chars().count() <= 220
                    && !g.extra_rules.iter().any(|x| x == &s)
                    && g.extra_rules.len() < 24
                {
                    g.extra_rules.push(s);
                }
            }
        }
    }
    g
}

/// Story bible file names discovered next to chapters/series (like glossary.toml).
pub const BIBLE_FILES: [&str; 2] = ["story-bible.md", "kumo-bible.md"];

/// Locate a story bible for a chapter (explicit path, chapter folder, up to 3 parents, output dir).
pub fn find_bible(input: &Path, output: Option<&Path>, explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.to_path_buf());
    }
    let base: PathBuf = if input.is_dir() {
        input.to_path_buf()
    } else {
        input
            .parent()
            .map(|p| {
                if p.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    p.to_path_buf()
                }
            })
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let mut dirs: Vec<PathBuf> = base.ancestors().take(4).map(|a| a.to_path_buf()).collect();
    if let Some(out) = output {
        dirs.push(out.to_path_buf());
    }
    for dir in dirs {
        for name in BIBLE_FILES {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Ask the model to create/update a compact story bible (Markdown) from chapter source lines,
/// an existing bible and the glossary. Returns clean Markdown.
pub fn extract_bible(
    cfg: &Config,
    lines: &[String],
    existing: &str,
    series: &str,
    glossary: &GlossaryFile,
) -> Result<String> {
    let client = AiClient::from_config(cfg, false)?;
    let mut corpus = String::new();
    for l in lines.iter().take(700) {
        let l = collapse_ws(l);
        if l.is_empty() {
            continue;
        }
        corpus.push_str(&l.chars().take(240).collect::<String>());
        corpus.push('\n');
        if corpus.len() > 24_000 {
            break;
        }
    }
    if corpus.trim().is_empty() {
        bail!("no source text found to build a story bible from");
    }
    let mut terms = String::new();
    for (k, v) in &glossary.terms {
        terms.push_str(&format!("- {k} => {v}\n"));
    }
    let existing_trim: String = existing.trim().chars().take(8000).collect();
    let system = format!(
        r#"You are KUMO Story Editor, a senior manga/manhwa localization editor building a compact story bible that keeps every chapter's translation consistent in tone, voices and jokes.
Use the chapter lines, the glossary and the existing bible below. Update/integrate the existing bible (keep accurate manual notes, correct or extend them with facts from the text). Never invent facts that are not supported by the lines; when unsure, write a short tentative note instead of guessing.
Return ONLY Markdown (no code fences) starting with:
# Story Bible — {series}

Use EXACTLY these sections (skip a section only if there is truly nothing to say):
## Premise & Setting
(2-4 sentences: genre, setting, current situation, tone of the series)
## Tone & Comedy
(register guide: for manga/manhwa scanlation, dialogue AND narration/captions normally use natural conversational Persian past unless the series is intentionally formal/historical; describe how jokes, sarcasm, insults and dramatic moments should read; recurring comedic style)
## Characters & Voices
(one bullet per character who speaks or is referenced: **Name (نام فارسی)** — role/relationships; personality; speech register & verbal tics; how they address others using natural spoken Persian forms (e.g. «پادشاهم»، «هیونگ‌نیم»، «داداش» — avoid stiff literal forms like «پادشاه من» unless the speaker is formal); how their jokes/insults sound. Keep 1-3 lines each.)
## Recurring Jokes & Catchphrases
(specific jokes, running gags, catchphrases and nicknames to preserve or adapt consistently)
## Continuity & Terminology Notes
(ongoing plot threads, ranks, power system rules, honorifics, translation decisions worth remembering)
Keep the whole bible under ~900 words, dense and useful for a translator who has not read earlier chapters."#
    );
    let user = format!(
        "Series: {series}\n\nGlossary:\n{terms}\n\nExisting story bible (may be empty):\n{existing_trim}\n\nChapter source lines:\n{corpus}"
    );
    let mut msgs = vec![msg_system(&system), msg_user(&user)];
    let budget = cfg.ai.max_tokens.max(4096);
    let mut content = String::new();
    let mut last_err: Option<anyhow::Error> = None;
    for attempt in 0..2 {
        match client.chat_with(&msgs, 0.25, budget) {
            Ok(c) if !c.trim().is_empty() => {
                content = c;
                break;
            }
            Ok(_) => {
                last_err = Some(anyhow::anyhow!("model returned an empty story bible"));
                if attempt == 0 {
                    msgs.push(msg_user(
                        "That reply was empty. Return ONLY the Markdown story bible starting with '# Story Bible — ...' with the required sections.",
                    ));
                }
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    if content.trim().is_empty() {
        return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("story bible extraction failed")));
    }
    let mut md = content.trim().to_string();
    if md.starts_with("```") {
        if let Some(nl) = md.find('\n') {
            md = md[nl + 1..].to_string();
        }
        if let Some(pos) = md.rfind("```") {
            md.truncate(pos);
        }
        md = md.trim().to_string();
    }
    if md.is_empty() {
        bail!("model returned an empty story bible");
    }
    if !md.starts_with('#') {
        md = format!("# Story Bible — {series}\n\n{md}");
    }
    // keep the file bounded so it always fits comfortably in prompts
    let bounded: String = md.chars().take(14_000).collect();
    Ok(bounded)
}

pub fn save_bible(path: &Path, markdown: &str) -> Result<()> {
    write_atomic_str(path, markdown)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glossary_roundtrip_and_merge() {
        let dir = std::env::temp_dir().join(format!("kumo-glossary-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("glossary.toml");
        let mut g = GlossaryFile {
            series: "Solo Leveling".into(),
            extra_rules: vec!["Jin-Woo speaks informally with close allies.".into()],
            terms: BTreeMap::new(),
        };
        g.terms.insert("Sung Jin-Woo".into(), "سونگ جین وو".into());
        g.save(&p).unwrap();
        let loaded = GlossaryFile::load(&p).unwrap();
        assert_eq!(loaded.terms["Sung Jin-Woo"], "سونگ جین وو");
        assert_eq!(loaded.extra_rules.len(), 1);
        let mut cfg = Config::default();
        cfg.style.glossary.insert("Shadow".into(), "سایه".into());
        merge_into_config(&mut cfg, &loaded);
        assert_eq!(cfg.style.glossary["Sung Jin-Woo"], "سونگ جین وو");
        assert_eq!(cfg.style.glossary["Shadow"], "سایه");
        assert_eq!(cfg.style.extra_rules.len(), 1);
        // a chapter living beside glossary.toml finds it via its parent folder
        assert_eq!(
            find_glossary(&dir.join("chapter-1"), None, None),
            Some(p.clone())
        );
        assert!(find_glossary(Path::new("/nonexistent-kumo-dir/x"), None, None).is_none());
        let nested = dir.join("ch1").join("pages");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(find_glossary(&nested, None, None), Some(p.clone()));
        let bible = dir.join("story-bible.md");
        std::fs::write(&bible, "# Story Bible — Solo Leveling\n").unwrap();
        assert_eq!(find_bible(&nested, None, None), Some(bible.clone()));
        assert_eq!(
            find_bible(&nested, None, Some(Path::new("/tmp/x.md"))),
            Some(PathBuf::from("/tmp/x.md"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_ai_json_shapes() {
        let existing = GlossaryFile::default();
        let v: Value = serde_json::json!({
            "terms": {"Aria": "آریا", "": "x", "long": ""},
            "extra_rules": ["Use informal tone.", "Use informal tone."]
        });
        let g = glossary_from_json(&v, &existing, "My Series");
        assert_eq!(g.series, "My Series");
        assert_eq!(g.terms["Aria"], "آریا");
        assert_eq!(g.terms.len(), 1);
        assert_eq!(g.extra_rules.len(), 1);
        let arr: Value = serde_json::json!([{"source":"Guild","target":"گیلد"}]);
        let g2 = glossary_from_json(&arr, &existing, "S");
        assert_eq!(g2.terms["Guild"], "گیلد");
    }
}
