//! Diagnostics + optional AI debugging companion.

use anyhow::Result;
use std::process::Command;

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::i18n::{tr, Lang};
use crate::text::{TextEngine, FAMILY_NORMAL};

pub fn collect_report(cfg: &Config, lang: Lang, cfg_path_explicit: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    let push = |lines: &mut Vec<String>, ok: bool, label: &str, detail: String| {
        let tag = if ok {
            tr(lang, "common.ok")
        } else {
            tr(lang, "common.warn")
        };
        let line = format!("[{tag}] {label}: {detail}");
        println!("{line}");
        lines.push(line);
    };
    let cfg_path = Config::resolve_path(cfg_path_explicit);
    push(
        &mut lines,
        cfg_path.exists(),
        tr(lang, "config.path"),
        format!(
            "{} (ui={}, target={})",
            cfg_path.display(),
            cfg.language,
            cfg.target_language
        ),
    );
    let home = Config::home_dir();
    let writable = std::fs::create_dir_all(&home).is_ok()
        && std::fs::metadata(&home)
            .map(|m| !m.permissions().readonly())
            .unwrap_or(false);
    push(
        &mut lines,
        writable,
        tr(lang, "doctor.config"),
        format!("{}", home.display()),
    );
    let mut te = TextEngine::new();
    let fit = te.fit(
        "سلام دنیا، کومو آماده است",
        400.0,
        120.0,
        FAMILY_NORMAL,
        700,
        48.0,
        10.0,
        1.45,
        4,
    );
    push(
        &mut lines,
        fit.size >= 10.0 && fit.width > 10.0,
        tr(lang, "doctor.fonts"),
        format!(
            "Vazirmatn / Lalezar / Noto Nastaliq Urdu loaded (fit {:.1}px, {:.0}px wide)",
            fit.size, fit.width
        ),
    );
    let out = std::env::temp_dir().join("kumo-doctor-test");
    let ok_out = std::fs::write(&out, b"ok").is_ok();
    let _ = std::fs::remove_file(&out);
    push(
        &mut lines,
        ok_out,
        tr(lang, "doctor.writable"),
        std::env::temp_dir().display().to_string(),
    );
    let has_key = !cfg.ai.api_key.trim().is_empty();
    push(
        &mut lines,
        has_key,
        tr(lang, "doctor.api"),
        format!(
            "base_url={} model={} vision_model={}",
            cfg.ai.base_url,
            cfg.ai.model,
            if cfg.ai.vision_model.trim().is_empty() {
                "(none)"
            } else {
                cfg.ai.vision_model.trim()
            }
        ),
    );
    if !has_key {
        let line = format!(
            "[{}] {}",
            tr(lang, "common.warn"),
            tr(lang, "doctor.no_key")
        );
        println!("{line}");
        lines.push(line);
    } else {
        match AiClient::from_config(cfg, false).and_then(|c| c.test_connection()) {
            Ok((reply, ms)) => push(
                &mut lines,
                true,
                tr(lang, "doctor.api"),
                format!(
                    "connected in {ms} ms — reply: {}",
                    reply.chars().take(40).collect::<String>()
                ),
            ),
            Err(e) => push(&mut lines, false, tr(lang, "doctor.api"), format!("{e}")),
        }
    }
    let ver = |cmd: &str, arg: &str| {
        Command::new(cmd)
            .arg(arg)
            .output()
            .ok()
            .map(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .unwrap_or_default()
    };
    let git = ver("git", "--version");
    let ff = ver("ffmpeg", "-version");
    push(
        &mut lines,
        !git.is_empty(),
        tr(lang, "doctor.tools"),
        format!(
            "git={} ffmpeg={}",
            if git.is_empty() {
                "missing (optional)"
            } else {
                &git
            },
            if ff.is_empty() {
                "missing (optional)"
            } else {
                "present"
            }
        ),
    );
    lines.join("\n")
}

pub fn run_doctor(
    cfg: &Config,
    lang: Lang,
    ai: bool,
    json: bool,
    cfg_path: Option<&str>,
) -> Result<()> {
    if !json {
        println!("\n☁️  {}", tr(lang, "doctor.title"));
    }
    let report = collect_report(cfg, lang, cfg_path);
    if !ai {
        if json {
            println!("{}", serde_json::json!({"ok": true, "report": report}));
        }
        return Ok(());
    }
    if cfg.ai.api_key.trim().is_empty() {
        println!(
            "[{}] {}",
            tr(lang, "common.warn"),
            tr(lang, "doctor.no_key")
        );
        if json {
            println!(
                "{}",
                serde_json::json!({"ok": false, "report": report, "ai": null})
            );
        }
        return Ok(());
    }
    let client = AiClient::from_config(cfg, false)?;
    let lang_name = if lang.is_fa() {
        "Persian (فارسی)"
    } else {
        "English"
    };
    let system = format!("You are KUMO's AI debugging companion. Analyze this diagnostic report from the KUMO manga translation studio and give concise, practical troubleshooting/next steps in {lang_name}. Point out configuration gaps and suggest improvements. Do not invent secrets.");
    let msgs = vec![msg_system(&system), msg_user(&report)];
    match client.chat(&msgs) {
        Ok(reply) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"ok": true, "report": report, "ai": reply})
                );
            } else {
                println!("\n🧠 {}\n{}\n", tr(lang, "doctor.ai"), reply.trim());
            }
        }
        Err(e) => {
            eprintln!(
                "[{}] {}: {e}",
                tr(lang, "common.warn"),
                tr(lang, "doctor.ask_failed")
            );
            if json {
                println!(
                    "{}",
                    serde_json::json!({"ok": false, "report": report, "ai_error": e.to_string()})
                );
            }
        }
    }
    Ok(())
}
