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
- Also write 0-6 short extra_rules for this series (e.g. formality/pronoun choices, honorific handling, how system windows read).
Return ONLY valid JSON:
{{"terms":{{"Source Name":"نام فارسی","Second Term":"..."}},"extra_rules":["rule one","rule two"]}}
Existing glossary (keep these unless clearly wrong):
{existing_txt}"#
    );
    let msgs = vec![
        msg_system(&system),
        msg_user(format!("Series: {series}\n\nChapter lines:\n{corpus}")),
    ];
    let content = client.chat_with(&msgs, 0.2, cfg.ai.max_tokens.min(4096))?;
    let v = extract_json(&content)?;
    Ok(glossary_from_json(&v, existing, series))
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
