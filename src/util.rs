//! Small shared utilities: atomic file writes and text helpers.

use anyhow::{Context, Result};
use std::path::Path;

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
    fn helpers() {
        assert_eq!(collapse_ws("  a \n b\tc "), "a b c");
        assert_eq!(xml_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&apos;");
    }
}
