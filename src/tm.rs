//! Persistent translation memory: reuses approved/existing translations across chapters and runs.
//!
//! Stored as a JSON array in `~/.kumo/tm.json` (KUMO_HOME aware); lookups are exact on a
//! normalised key plus a conservative fuzzy pass for near-identical lines (e.g. repeated SFX).

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::util::{collapse_ws, write_atomic_str};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmEntry {
    pub source: String,
    pub translation: String,
    #[serde(default = "d_kind")]
    pub kind: String,
    #[serde(default = "d_target")]
    pub target: String,
    #[serde(default = "d_count")]
    pub count: u32,
    #[serde(default)]
    pub updated: String,
    #[serde(default)]
    pub series: String,
}

fn d_kind() -> String {
    "speech".into()
}
fn d_target() -> String {
    "fa".into()
}
fn d_count() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmHit {
    pub translation: String,
    pub fuzzy: bool,
    pub source: String,
}

pub struct TranslationMemory {
    path: PathBuf,
    entries: Vec<TmEntry>,
    index: HashMap<String, usize>,
    dirty: bool,
    max_entries: usize,
}

/// Normalise source text for matching: lowercase, collapse whitespace, unify common punctuation.
pub fn normalize_source(text: &str) -> String {
    let collapsed = collapse_ws(text)
        .to_lowercase()
        .replace(['’', '‘'], "'")
        .replace(['“', '”'], "\"")
        .replace(['–', '—'], "-");
    collapsed
        .trim_matches(|c: char| c == '"' || c == '\'')
        .to_string()
}

fn key_of(target: &str, kind: &str, source: &str) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        target.trim().to_lowercase(),
        kind.trim().to_lowercase(),
        normalize_source(source)
    )
}

/// Levenshtein distance over chars, with an early-exit ceiling for speed.
fn levenshtein_bounded(a: &[char], b: &[char], max: usize) -> usize {
    let (n, m) = (a.len(), b.len());
    if n.abs_diff(m) > max {
        return max + 1;
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        let mut row_min = cur[0];
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            row_min = row_min.min(cur[j]);
        }
        if row_min > max {
            return max + 1;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[m]
}

impl TranslationMemory {
    pub fn default_path() -> PathBuf {
        Config::home_path("tm.json")
    }

    pub fn open_default() -> Self {
        Self::open(Self::default_path())
    }

    pub fn open(path: PathBuf) -> Self {
        let entries = load_entries(&path).unwrap_or_default();
        let mut tm = Self {
            path,
            entries,
            index: HashMap::new(),
            dirty: false,
            max_entries: 60_000,
        };
        tm.rebuild_index();
        tm
    }

    fn rebuild_index(&mut self) {
        self.index.clear();
        for (i, e) in self.entries.iter().enumerate() {
            self.index.insert(key_of(&e.target, &e.kind, &e.source), i);
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[TmEntry] {
        &self.entries
    }

    /// Exact lookup on normalised source, restricted to target language and bubble kind.
    pub fn lookup(&self, source: &str, target: &str, kind: &str) -> Option<TmHit> {
        let key = key_of(target, kind, source);
        if let Some(&idx) = self.index.get(&key) {
            let e = &self.entries[idx];
            if !e.translation.trim().is_empty() {
                return Some(TmHit {
                    translation: e.translation.clone(),
                    fuzzy: false,
                    source: e.source.clone(),
                });
            }
        }
        None
    }

    /// Conservative fuzzy lookup for near-identical lines (>= 12 chars, <= 8% edit distance).
    pub fn lookup_fuzzy(&self, source: &str, target: &str, kind: &str) -> Option<TmHit> {
        let norm = normalize_source(source);
        let chars: Vec<char> = norm.chars().collect();
        if chars.len() < 12 {
            return None;
        }
        let max_dist = (chars.len() / 14).max(1);
        let target_low = target.trim().to_lowercase();
        let kind_low = kind.trim().to_lowercase();
        let mut best: Option<(usize, usize)> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.target.trim().to_lowercase() != target_low
                || e.kind.trim().to_lowercase() != kind_low
            {
                continue;
            }
            let other: Vec<char> = normalize_source(&e.source).chars().collect();
            if other.len().abs_diff(chars.len()) > max_dist {
                continue;
            }
            if let Some((dist, _)) = best {
                if dist == 0 {
                    break;
                }
            }
            let d = levenshtein_bounded(&chars, &other, max_dist);
            if d <= max_dist && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, i));
            }
        }
        best.and_then(|(_, idx)| {
            let e = &self.entries[idx];
            if e.translation.trim().is_empty() {
                None
            } else {
                Some(TmHit {
                    translation: e.translation.clone(),
                    fuzzy: true,
                    source: e.source.clone(),
                })
            }
        })
    }

    fn bump_use(&mut self, source: &str, target: &str, kind: &str) {
        let key = key_of(target, kind, source);
        if let Some(&idx) = self.index.get(&key) {
            self.entries[idx].count = self.entries[idx].count.saturating_add(1);
            self.dirty = true;
        }
    }

    /// Record an exact lookup hit (increments reuse counter).
    pub fn note_hit(&mut self, hit: &TmHit, target: &str, kind: &str) {
        if !hit.fuzzy {
            self.bump_use(&hit.source, target, kind);
        }
    }

    /// Insert or update a translation. `series` is optional provenance only.
    pub fn insert(
        &mut self,
        source: &str,
        translation: &str,
        kind: &str,
        target: &str,
        series: &str,
    ) {
        let src = collapse_ws(source);
        let tr = collapse_ws(translation);
        if src.chars().count() < 2 || tr.is_empty() {
            return;
        }
        let key = key_of(target, kind, &src);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        if let Some(&idx) = self.index.get(&key) {
            let e = &mut self.entries[idx];
            if e.translation != tr {
                e.translation = tr;
                e.updated = now;
            }
            e.count = e.count.saturating_add(1);
            if !series.is_empty() {
                e.series = series.to_string();
            }
            self.dirty = true;
            return;
        }
        if self.entries.len() >= self.max_entries {
            // Evict the least-used entry to keep memory/disk bounded.
            if let Some((pos, _)) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| (e.count, e.updated.clone()))
            {
                self.entries.remove(pos);
                self.rebuild_index();
            }
        }
        self.entries.push(TmEntry {
            source: src,
            translation: tr,
            kind: kind.trim().to_lowercase(),
            target: target.trim().to_lowercase(),
            count: 1,
            updated: now,
            series: series.to_string(),
        });
        self.index.insert(key, self.entries.len() - 1);
        self.dirty = true;
    }

    pub fn save(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let json = serde_json::to_string_pretty(&self.entries)?;
        write_atomic_str(&self.path, &json)?;
        self.dirty = false;
        Ok(())
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.index.clear();
        self.dirty = true;
    }

    /// Aggregate stats: (entries, total uses, series count).
    pub fn stats(&self) -> (usize, u64, usize) {
        let uses: u64 = self.entries.iter().map(|e| e.count as u64).sum();
        let mut series: Vec<&str> = self
            .entries
            .iter()
            .map(|e| e.series.as_str())
            .filter(|s| !s.is_empty())
            .collect();
        series.sort_unstable();
        series.dedup();
        (self.entries.len(), uses, series.len())
    }
}

fn load_entries(path: &Path) -> Option<Vec<TmEntry>> {
    let txt = std::fs::read_to_string(path).ok()?;
    if let Ok(v) = serde_json::from_str::<Vec<TmEntry>>(&txt) {
        return Some(v);
    }
    // tolerate JSONL / one-object-per-line files
    let mut out = Vec::new();
    for line in txt.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if let Ok(e) = serde_json::from_str::<TmEntry>(l) {
            out.push(e);
        }
    }
    Some(out)
}

/// A tiny shared helper to write the TM to disk, logging failures without aborting a chapter.
pub fn save_best_effort(tm: &mut TranslationMemory) {
    if let Err(e) = tm.save() {
        eprintln!("[kumo] warning: could not save translation memory: {e}");
    }
}

/// Search entries containing `needle` (case-insensitive) for the `tm search` command.
pub fn search<'a>(tm: &'a TranslationMemory, needle: &str, limit: usize) -> Vec<&'a TmEntry> {
    let n = needle.trim().to_lowercase();
    if n.is_empty() {
        return Vec::new();
    }
    tm.entries()
        .iter()
        .filter(|e| {
            e.source.to_lowercase().contains(&n) || e.translation.to_lowercase().contains(&n)
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kumo-tm-{tag}-{}.json", std::process::id()))
    }

    #[test]
    fn exact_lookup_is_normalised_and_persistent() {
        let path = tmp_path("exact");
        let _ = std::fs::remove_file(&path);
        {
            let mut tm = TranslationMemory::open(path.clone());
            tm.insert("  Hello   there! ", "سلام!", "speech", "fa", "series-a");
            assert_eq!(
                tm.lookup("hello there!", "fa", "speech")
                    .unwrap()
                    .translation,
                "سلام!"
            );
            // kind and target are part of the key
            assert!(tm.lookup("hello there!", "fa", "narration").is_none());
            assert!(tm.lookup("hello there!", "en", "speech").is_none());
            tm.save().unwrap();
        }
        let tm2 = TranslationMemory::open(path.clone());
        assert_eq!(tm2.len(), 1);
        assert_eq!(tm2.entries()[0].series, "series-a");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn fuzzy_matches_near_identical_lines_only() {
        let mut tm = TranslationMemory::open(tmp_path("fuzzy"));
        tm.insert(
            "I will never forgive you for what you did!",
            "هیچ‌وقت تو رو برای کاری که کردی نمی‌بخشم!",
            "speech",
            "fa",
            "",
        );
        let hit = tm
            .lookup_fuzzy(
                "I will never forgive you for what you did!!",
                "fa",
                "speech",
            )
            .expect("near-identical line should fuzzy match");
        assert!(hit.fuzzy);
        assert!(tm
            .lookup_fuzzy("Completely different sentence entirely", "fa", "speech")
            .is_none());
        assert!(tm
            .lookup_fuzzy(
                "I will never forgive you for what you did!",
                "fa",
                "narration"
            )
            .is_none());
    }

    #[test]
    fn insert_updates_usage_counts_and_eviction_bounded() {
        let mut tm = TranslationMemory::open(tmp_path("count"));
        tm.max_entries = 2;
        tm.insert("one line", "یک", "speech", "fa", "");
        tm.insert("one line", "یک", "speech", "fa", "");
        tm.insert("second line", "دو", "speech", "fa", "");
        tm.insert("third line", "سه", "speech", "fa", "");
        assert!(tm.len() <= 2);
        // least-used ("one line" has count 2; second/third have 1) should be evicted
        assert!(tm.lookup("one line", "fa", "speech").is_some());
    }
}
