//! Learn from corrected translation caches / sidecars into the persistent translation memory.
//! Useful after a human edits translations in the dashboard editor or cache files.

use anyhow::{bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::tm::TranslationMemory;

#[derive(Debug, Clone, Serialize, Default)]
pub struct LearnReport {
    pub annotation_files: usize,
    pub novel_files: usize,
    pub pairs_found: usize,
    pub pairs_updated: usize,
    pub tm_entries: usize,
}

fn is_divider(s: &str) -> bool {
    matches!(s.trim(), "❖" | "* * *" | "***" | "---" | "—")
}

fn json_files(root: &Path) -> Vec<PathBuf> {
    if root.is_file() {
        return if root.extension().and_then(|e| e.to_str()) == Some("json") {
            vec![root.to_path_buf()]
        } else {
            Vec::new()
        };
    }
    let mut files: Vec<PathBuf> = walkdir::WalkDir::new(root)
        .max_depth(6)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .map(|e| e.path().to_path_buf())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    files.sort();
    files
}

/// Scan caches (manga annotations and novel chapter caches) and upsert every source/translation
/// pair into the translation memory. Returns counts for reporting.
pub fn learn_from_path(cfg: &Config, path: &Path) -> Result<LearnReport> {
    if !path.exists() {
        bail!("path not found: {}", path.display());
    }
    let mut tm = TranslationMemory::open_default();
    let mut report = LearnReport::default();
    let target = cfg.target_language.clone();
    for file in json_files(path) {
        let Ok(txt) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) else {
            continue;
        };
        // 1) manga / webtoon annotation caches or sidecars: {"bubbles":[...]}
        if let Some(arr) = v.get("bubbles").and_then(|b| b.as_array()) {
            let mut any = false;
            for item in arr {
                let src = item
                    .get("text")
                    .or_else(|| item.get("source"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim();
                let Some(tr) = item
                    .get("translated")
                    .or_else(|| item.get("translation"))
                    .and_then(|x| x.as_str())
                    .map(|t| t.trim())
                    .filter(|t| !t.is_empty())
                else {
                    continue;
                };
                if src.is_empty() {
                    continue;
                }
                if src.eq_ignore_ascii_case(tr) && src.chars().any(|c| c.is_alphabetic()) {
                    continue;
                }
                let kind = match item
                    .get("type")
                    .or_else(|| item.get("kind"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_lowercase()
                    .as_str()
                {
                    "narration" => "narration",
                    "thought" => "thought",
                    "system" => "system",
                    "sfx" => "sfx",
                    "shout" => "shout",
                    _ => "speech",
                };
                let before = tm
                    .lookup(src, &target, kind)
                    .map(|h| h.translation)
                    .unwrap_or_default();
                tm.insert(src, tr, kind, &target, "");
                report.pairs_found += 1;
                if before != tr {
                    report.pairs_updated += 1;
                }
                any = true;
            }
            if any {
                report.annotation_files += 1;
            }
            continue;
        }
        // 2) novel chapter caches: {"title_source","title_translated","paragraphs":[[src,tr],...]}
        if v.get("paragraphs").and_then(|p| p.as_array()).is_some() {
            let title_src = v
                .get("title_source")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            let title_tr = v
                .get("title_translated")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim();
            let mut any = false;
            if !title_src.is_empty()
                && !title_tr.is_empty()
                && !title_src.eq_ignore_ascii_case(title_tr)
            {
                let before = tm
                    .lookup(title_src, &target, "novel-title")
                    .map(|h| h.translation)
                    .unwrap_or_default();
                tm.insert(title_src, title_tr, "novel-title", &target, "");
                report.pairs_found += 1;
                if before != title_tr {
                    report.pairs_updated += 1;
                }
                any = true;
            }
            if let Some(paras) = v.get("paragraphs").and_then(|p| p.as_array()) {
                for item in paras {
                    let (src, tr) = match item {
                        serde_json::Value::Array(a) if a.len() >= 2 => (
                            a[0].as_str().unwrap_or("").trim(),
                            a[1].as_str().unwrap_or("").trim(),
                        ),
                        serde_json::Value::Object(o) => (
                            o.get("source")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .trim(),
                            o.get("translation")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .trim(),
                        ),
                        _ => continue,
                    };
                    if src.is_empty() || tr.is_empty() || is_divider(src) || is_divider(tr) {
                        continue;
                    }
                    if src.eq_ignore_ascii_case(tr) && src.chars().any(|c| c.is_alphabetic()) {
                        continue;
                    }
                    let before = tm
                        .lookup(src, &target, "novel")
                        .map(|h| h.translation)
                        .unwrap_or_default();
                    tm.insert(src, tr, "novel", &target, "");
                    report.pairs_found += 1;
                    if before != tr {
                        report.pairs_updated += 1;
                    }
                    any = true;
                }
            }
            if any {
                report.novel_files += 1;
            }
        }
    }
    tm.save()?;
    report.tm_entries = tm.len();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tm::TranslationMemory;
    use std::sync::Mutex;

    // Serialize tests that touch the shared KUMO_HOME translation memory.
    static LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn learns_from_annotation_and_novel_caches() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let base = std::env::temp_dir().join(format!("kumo-learn-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let home = base.join("home");
        std::env::set_var("KUMO_HOME", &home);
        // fresh TM
        let _ = std::fs::remove_file(TranslationMemory::default_path());

        let ann_dir = base.join("out/_cache/annotations");
        std::fs::create_dir_all(&ann_dir).unwrap();
        std::fs::write(
            ann_dir.join("001.annotations.json"),
            r#"{"bubbles":[
              {"type":"speech","text":"Hello there!","translated":"سلام!"},
              {"type":"shout","text":"Run!","translated":"بدو!"},
              {"type":"speech","text":"Untranslated","translated":""},
              {"type":"speech","text":"Same","translated":"Same"}
            ]}"#,
        )
        .unwrap();
        let novel_dir = base.join("out/_cache/novel");
        std::fs::create_dir_all(&novel_dir).unwrap();
        std::fs::write(
            novel_dir.join("ch-0001.json"),
            r#"{"title_source":"Chapter 1","title_translated":"فصل ۱","paragraphs":[["A long paragraph.","یک پاراگراف طولانی."],["❖","❖"]]}"#,
        )
        .unwrap();
        // unrelated json must be ignored
        std::fs::write(base.join("out/other.json"), r#"{"x":1}"#).unwrap();

        let cfg = Config::default();
        let rep = learn_from_path(&cfg, &base.join("out")).unwrap();
        assert_eq!(rep.annotation_files, 1, "{rep:?}");
        assert_eq!(rep.novel_files, 1, "{rep:?}");
        assert_eq!(rep.pairs_found, 4, "{rep:?}"); // 2 bubbles + title + 1 paragraph
        let tm = TranslationMemory::open_default();
        assert_eq!(
            tm.lookup("Hello there!", "fa", "speech")
                .unwrap()
                .translation,
            "سلام!"
        );
        assert_eq!(
            tm.lookup("Run!", "fa", "shout").unwrap().translation,
            "بدو!"
        );
        assert_eq!(
            tm.lookup("Chapter 1", "fa", "novel-title")
                .unwrap()
                .translation,
            "فصل ۱"
        );
        assert_eq!(
            tm.lookup("A long paragraph.", "fa", "novel")
                .unwrap()
                .translation,
            "یک پاراگراف طولانی."
        );
        assert!(tm.lookup("Same", "fa", "speech").is_none());
        // learning again updates nothing
        let rep2 = learn_from_path(&cfg, &base.join("out")).unwrap();
        assert_eq!(rep2.pairs_updated, 0, "{rep2:?}");
        std::env::remove_var("KUMO_HOME");
        let _ = std::fs::remove_dir_all(&base);
    }
}
