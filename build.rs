//! Windows executable icon embedding (best-effort, no external crates).
//! On Windows, compiles `assets/kumo.ico` with the Windows SDK `rc.exe` and links the resource
//! into kumo.exe so Explorer, the taskbar and shortcuts show the KUMO mark. If the resource
//! compiler is unavailable the build still succeeds (installer shortcuts use kumo.ico directly).

use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where").arg("rc.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let p = PathBuf::from(line.trim());
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let mut versions: Vec<(u32, PathBuf)> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(base) = std::env::var(var) {
            let bin = Path::new(&base).join("Windows Kits").join("10").join("bin");
            let Ok(rd) = std::fs::read_dir(&bin) else {
                continue;
            };
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                let ver = name
                    .split('.')
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                for arch in ["x64", "x86", "arm64"] {
                    let rc = entry.path().join(arch).join("rc.exe");
                    if rc.is_file() {
                        versions.push((ver, rc.clone()));
                        break;
                    }
                }
            }
        }
    }
    versions.sort_by_key(|a| std::cmp::Reverse(a.0));
    versions.into_iter().map(|(_, p)| p).next()
}

fn main() {
    println!("cargo:rerun-if-changed=assets/kumo.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let icon = manifest.join("assets").join("kumo.ico");
    if !icon.is_file() {
        return;
    }
    let Some(rc_exe) = find_rc() else {
        println!("cargo:warning=rc.exe not found; skipping Windows icon resource");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default());
    let rc_file = out.join("kumo_icon.rc");
    let res_file = out.join("kumo_icon.res");
    let icon_rc = icon.display().to_string().replace('\\', "/");
    let rc_body = format!("1 ICON \"{icon_rc}\"\n");
    if std::fs::write(&rc_file, rc_body).is_err() {
        return;
    }
    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    match status {
        Ok(s) if s.success() && res_file.is_file() => {
            println!("cargo:rustc-link-arg={}", res_file.display());
        }
        Ok(s) => println!("cargo:warning=rc.exe failed ({s}); continuing without icon"),
        Err(e) => println!("cargo:warning=could not run rc.exe ({e}); continuing without icon"),
    }
}
