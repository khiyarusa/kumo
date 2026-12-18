//! Small shared utilities: atomic file writes and text helpers.

use anyhow::{Context, Result};
use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Write bytes to `path` atomically (temp file in the same folder, then rename).
/// Prevents truncated configs, caches and PDFs if KUMO is interrupted mid-write.
pub fn temp_sibling(path: &Path) -> std::path::PathBuf {
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    path.with_file_name(format!(
        ".{}.tmp-{pid}-{nanos}",
        path.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "kumo".into())
    ))
}

/// Move a finished temp file into place, replacing `path` safely (works on Windows too).
pub fn commit_tmp(tmp: &Path, path: &Path) -> Result<()> {
    if let Err(first) = std::fs::rename(tmp, path) {
        // Windows does not always replace an existing destination in one step.
        if path.exists() {
            let _ = std::fs::remove_file(path);
            std::fs::rename(tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        } else {
            let _ = std::fs::remove_file(tmp);
            return Err(first).with_context(|| format!("replacing {}", path.display()));
        }
    }
    Ok(())
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
    }
    let tmp = temp_sibling(path);
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    commit_tmp(&tmp, path)
}

pub fn write_atomic_str(path: &Path, text: &str) -> Result<()> {
    write_atomic(path, text.as_bytes())
}

/// Collapse whitespace and trim; used for cache/TM keys and display.
pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Alias used for XHTML text nodes.
pub fn html_escape(s: &str) -> String {
    xml_escape(s)
}

/// Minimal XML escaping for ComicInfo.xml and reports.
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

/// Natural, case-insensitive ordering: "page2" < "page10", "001" < "002" < "010".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut ai, mut bi) = (a.char_indices().peekable(), b.char_indices().peekable());
    let bb = b.as_bytes();
    while ai.peek().is_some() && bi.peek().is_some() {
        let (i, ca) = *ai.peek().unwrap();
        let (j, _) = *bi.peek().unwrap();
        if ca.is_ascii_digit() && bb[j].is_ascii_digit() {
            // compare the full digit runs numerically (ignoring leading zeros)
            let a_start = i;
            while ai.peek().map(|(_, c)| c.is_ascii_digit()).unwrap_or(false) {
                ai.next();
            }
            let a_end = ai.peek().map(|(k, _)| *k).unwrap_or(a.len());
            let b_start = j;
            while bi.peek().map(|(_, c)| c.is_ascii_digit()).unwrap_or(false) {
                bi.next();
            }
            let b_end = bi.peek().map(|(k, _)| *k).unwrap_or(b.len());
            let na = a[a_start..a_end].trim_start_matches('0');
            let nb = b[b_start..b_end].trim_start_matches('0');
            let ord = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if ord != Ordering::Equal {
                return ord;
            }
            continue;
        }
        let la = ca.to_lowercase().next().unwrap_or(ca);
        let lb = b[j..]
            .chars()
            .next()
            .unwrap_or('\0')
            .to_lowercase()
            .next()
            .unwrap_or('\0');
        let ord = la.cmp(&lb);
        if ord != Ordering::Equal {
            return ord;
        }
        ai.next();
        bi.next();
    }
    ai.peek().is_some().cmp(&bi.peek().is_some())
}

/// Sort page/file paths the way humans expect (natural order on file names).
pub fn natural_sort_paths(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| {
        let an = a
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let bn = b
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        natural_cmp(&an, &bn).then_with(|| a.cmp(b))
    });
}

/// Hidden OS junk that must never be treated as a manga page.
pub fn is_junk_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if name.is_empty() || name.starts_with('.') || name.starts_with("._") {
        return true;
    }
    let lower = name.to_lowercase();
    if matches!(lower.as_str(), "thumbs.db" | "desktop.ini") {
        return true;
    }
    // macOS resource-fork folders inside CBZ archives
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s == "__MACOSX"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn atomic_write_replaces_existing() {
        let dir = std::env::temp_dir().join(format!("kumo-util-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        write_atomic_str(&p, "one").unwrap();
        write_atomic_str(&p, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "two");
        let leftovers = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(leftovers, 1, "temp files must be cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn natural_order_and_junk_filter() {
        let mut v: Vec<PathBuf> = [
            "page10.png",
            "page2.png",
            "page1.png",
            "Page3.png",
            "page02b.png",
        ]
        .iter()
        .map(std::path::PathBuf::from)
        .collect();
        natural_sort_paths(&mut v);
        let names: Vec<String> = v
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            [
                "page1.png",
                "page2.png",
                "page02b.png",
                "Page3.png",
                "page10.png"
            ]
        );
        assert!(is_junk_file(Path::new("/x/._001.jpg")));
        assert!(is_junk_file(Path::new("/x/.hidden.png")));
        assert!(is_junk_file(Path::new("/x/__MACOSX/001.jpg")));
        assert!(is_junk_file(Path::new("/x/Thumbs.db")));
        assert!(!is_junk_file(Path::new("/x/001.jpg")));
    }
    #[test]
    fn helpers() {
        assert_eq!(collapse_ws("  a \n b\tc "), "a b c");
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }
}
