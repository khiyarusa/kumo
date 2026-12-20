//! Friendly interactive menu for `kumo` (no arguments) — designed for double-click on Windows
//! and quick interactive use in any terminal. Uses ANSI colours when the terminal supports them
//! and plain text otherwise. Every action is also available as a regular CLI subcommand.

use anyhow::Result;
use std::io::{self, IsTerminal, Write};

use crate::config::Config;
use crate::i18n::Lang;
use crate::{doctor, dream, novel, pipeline, ui};

fn colors_enabled() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if !cfg!(windows) {
        return true;
    }
    // Windows Terminal / modern terminals advertise WT_SESSION or TERM; classic consoles work
    // too once console.rs has enabled virtual-terminal processing + UTF-8 output.
    std::env::var_os("WT_SESSION").is_some()
        || std::env::var_os("TERM").is_some()
        || std::env::var_os("ConEmuANSI").is_some()
        || crate::console::ansi_enabled()
}

fn paint(code: &str, s: &str) -> String {
    if colors_enabled() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_string()
    }
}

fn ask(prompt: &str) -> Option<String> {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_string()),
    }
}

fn pause(fa: bool) {
    let _ = ask(if fa {
        "\nبرای ادامه Enter بزن…"
    } else {
        "\nPress Enter to continue…"
    });
}

fn ask_nonempty(prompt: &str, fa: bool, what: &str) -> Option<String> {
    loop {
        let v = ask(prompt)?;
        if !v.is_empty() {
            return Some(v);
        }
        println!(
            "  {}",
            if fa {
                format!("{what} لازم است.")
            } else {
                format!("{what} is required.")
            }
        );
    }
}

fn line(fa: bool, en: &str, fa_txt: &str) -> String {
    if fa {
        fa_txt.to_string()
    } else {
        en.to_string()
    }
}

fn show_banner(cfg: &Config, lang: Lang) {
    let fa = lang.is_fa();
    let c = |code: &str, s: &str| paint(code, s);
    println!();
    println!(
        "  {}  {}",
        c("1;38;5;117", "☁️  KUMO"),
        c("2", &format!("v{}", env!("CARGO_PKG_VERSION")))
    );
    println!(
        "  {}",
        c(
            "2",
            &line(
                fa,
                "AI manga, manhwa & light-novel translation studio",
                "استودیوی ترجمه‌ی مانگا، مانهوا و رمان با هوش مصنوعی"
            )
        )
    );
    let has_key = !cfg.ai.api_key.trim().is_empty();
    let key_state = if has_key {
        c("32", if fa { "متصل ✓" } else { "configured ✓" })
    } else {
        c(
            "33",
            if fa {
                "کلید API تنظیم نشده"
            } else {
                "no API key yet"
            },
        )
    };
    let vision = if cfg.ai.vision_model.trim().is_empty() {
        line(fa, "none", "ندارد")
    } else {
        cfg.ai.vision_model.clone()
    };
    println!(
        "  {} {}   {} {}   {} {}   {} {}",
        c("36", "API:"),
        key_state,
        c("36", if fa { "مدل:" } else { "Model:" }),
        cfg.ai.model,
        c("36", if fa { "زبان:" } else { "Lang:" }),
        cfg.language,
        c("36", if fa { "بینایی:" } else { "Vision:" }),
        vision
    );
    println!(
        "  {}",
        c(
            "2",
            &format!("config: {}", Config::resolve_path(None).display())
        )
    );
    println!();
}

fn run_translate_flow(cfg: &Config, lang: Lang) -> Result<()> {
    let fa = lang.is_fa();
    println!(
        "\n{}",
        paint(
            "1;36",
            &line(
                fa,
                "── Translate a manga / manhwa chapter ──",
                "── ترجمه‌ی یک فصل مانگا / مانهوا ──"
            )
        )
    );
    let input = ask_nonempty(
        &line(
            fa,
            "  Input folder / CBZ / image path: ",
            "  مسیر پوشه / فایل CBZ / تصویر: ",
        ),
        fa,
        "path",
    )
    .unwrap_or_default();
    if input.is_empty() {
        return Ok(());
    }
    let out = ask(&line(
        fa,
        "  Output folder (Enter = default): ",
        "  پوشه‌ی خروجی (Enter = پیش‌فرض): ",
    ))
    .unwrap_or_default();
    let fmts = ask(&line(
        fa,
        "  Formats (Enter = config default; e.g. pdf,cbz,pages,long): ",
        "  فرمت‌ها (Enter = پیش‌فرض تنظیمات؛ مثلاً pdf,cbz,pages,long): ",
    ))
    .unwrap_or_default();
    let mock_ans = ask(&line(
        fa,
        "  Offline mock mode? (y/N): ",
        "  حالت آزمایشی آفلاین؟ (بله/خیر): ",
    ))
    .unwrap_or_default();
    let mock = matches!(
        mock_ans.to_lowercase().as_str(),
        "y" | "yes" | "b" | "بله" | "1"
    );
    let opts = pipeline::TranslateOptions {
        input: std::path::PathBuf::from(&input),
        output: if out.is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(&out))
        },
        mock,
        force: false,
        no_end_page: false,
        annotations_only: false,
        glossary: None,
        series: None,
        formats: if fmts.is_empty() {
            None
        } else {
            Some(vec![fmts])
        },
        json: false,
        quality: None,
        bible: None,
        translate_only: false,
    };
    match pipeline::run_translate(cfg, opts, lang) {
        Ok(()) => {}
        Err(e) => println!("\n{} {e:#}", paint("31;1", "✗")),
    }
    pause(fa);
    Ok(())
}

fn run_series_flow(cfg: &Config, lang: Lang) -> Result<()> {
    let fa = lang.is_fa();
    println!(
        "\n{}",
        paint(
            "1;36",
            &line(
                fa,
                "── Translate a whole series ──",
                "── ترجمه‌ی یک سری کامل ──"
            )
        )
    );
    let input = ask_nonempty(
        &line(
            fa,
            "  Series folder (contains chapter folders / CBZ): ",
            "  پوشه‌ی سری (شامل پوشه‌های فصل / CBZ): ",
        ),
        fa,
        "path",
    )
    .unwrap_or_default();
    if input.is_empty() {
        return Ok(());
    }
    let out = ask(&line(
        fa,
        "  Output folder (Enter = default): ",
        "  پوشه‌ی خروجی (Enter = پیش‌فرض): ",
    ))
    .unwrap_or_default();
    let skip = ask(&line(
        fa,
        "  Skip chapters that already have a PDF? (y/N): ",
        "  فصل‌هایی که PDF دارن رد بشن؟ (بله/خیر): ",
    ))
    .unwrap_or_default();
    let opts = pipeline::SeriesOptions {
        input: std::path::PathBuf::from(&input),
        output: if out.is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(&out))
        },
        mock: false,
        force: false,
        no_end_page: false,
        skip_existing: matches!(
            skip.to_lowercase().as_str(),
            "y" | "yes" | "b" | "بله" | "1"
        ),
        glossary: None,
        formats: None,
        json: false,
        quality: None,
        bible: None,
    };
    match pipeline::run_series(cfg, opts, lang) {
        Ok(()) => {}
        Err(e) => println!("\n{} {e:#}", paint("31;1", "✗")),
    }
    pause(fa);
    Ok(())
}

fn run_novel_flow(cfg: &Config, lang: Lang) -> Result<()> {
    let fa = lang.is_fa();
    println!(
        "\n{}",
        paint(
            "1;36",
            &line(
                fa,
                "── Translate a light novel / web novel ──",
                "── ترجمه‌ی رمان / وب‌نول ──"
            )
        )
    );
    let input = ask_nonempty(
        &line(
            fa,
            "  Input EPUB / TXT / MD / HTML file or folder: ",
            "  مسیر فایل EPUB / TXT / MD / HTML یا پوشه: ",
        ),
        fa,
        "path",
    )
    .unwrap_or_default();
    if input.is_empty() {
        return Ok(());
    }
    let out = ask(&line(
        fa,
        "  Output folder (Enter = default): ",
        "  پوشه‌ی خروجی (Enter = پیش‌فرض): ",
    ))
    .unwrap_or_default();
    let fmts = ask(&line(
        fa,
        "  Formats (Enter = pdf,epub,md; e.g. pdf,epub,md,txt,pages): ",
        "  فرمت‌ها (Enter = pdf,epub,md؛ مثلاً pdf,epub,md,txt,pages): ",
    ))
    .unwrap_or_default();
    let title = ask(&line(
        fa,
        "  Book title override (Enter = from file): ",
        "  عنوان کتاب (Enter = از فایل): ",
    ))
    .unwrap_or_default();
    let author = ask(&line(
        fa,
        "  Author (Enter = from file/config): ",
        "  نویسنده (Enter = از فایل/تنظیمات): ",
    ))
    .unwrap_or_default();
    let tone = ask(&line(
        fa,
        "  Tone: [1] default  [2] colloquial  [3] formal: ",
        "  لحن: [1] پیش‌فرض  [2] محاوره‌ای  [3] رسمی: ",
    ))
    .unwrap_or_default();
    let tone_opt = match tone.as_str() {
        "2" => Some("colloquial".to_string()),
        "3" => Some("formal".to_string()),
        _ => None,
    };
    let opts = novel::NovelOptions {
        input: std::path::PathBuf::from(&input),
        output: if out.is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(&out))
        },
        formats: if fmts.is_empty() {
            None
        } else {
            Some(vec![fmts])
        },
        mock: false,
        force: false,
        glossary: None,
        series: None,
        title: if title.is_empty() { None } else { Some(title) },
        author: if author.is_empty() {
            None
        } else {
            Some(author)
        },
        tone: tone_opt,
        json: false,
        quality: None,
        bible: None,
    };
    match novel::run_novel(cfg, opts) {
        Ok(()) => {}
        Err(e) => println!("\n{} {e:#}", paint("31;1", "✗")),
    }
    pause(fa);
    Ok(())
}

fn run_setup_flow(cfg_path: Option<&str>, lang: Lang) -> Result<()> {
    let fa = lang.is_fa();
    println!(
        "\n{}",
        paint(
            "1;36",
            &line(fa, "── Setup wizard ──", "── راه‌اندازی سریع ──")
        )
    );
    let mut cfg = Config::load_disk(cfg_path).unwrap_or_default();
    println!(
        "  {}",
        paint(
            "2",
            &line(
                fa,
                "Press Enter to keep the current value shown in [brackets].",
                "برای حفظ مقدار فعلی داخل [کروشه] فقط Enter بزن."
            )
        )
    );
    let cur_lang = cfg.language.clone();
    let l = ask(&format!(
        "  {} [{}]: ",
        line(fa, "UI language (en/fa)", "زبان رابط (en/fa)"),
        cur_lang
    ))
    .unwrap_or_default();
    if matches!(l.to_lowercase().as_str(), "en" | "fa") {
        cfg.language = l.to_lowercase();
    }
    let t = ask(&format!(
        "  {} [{}]: ",
        line(fa, "Target language (fa/en)", "زبان مقصد (fa/en)"),
        cfg.target_language
    ))
    .unwrap_or_default();
    if !t.is_empty() {
        cfg.target_language = t;
    }
    let b = ask(&format!(
        "  {} [{}]: ",
        line(fa, "API base URL", "آدرس پایه‌ی API"),
        cfg.ai.base_url
    ))
    .unwrap_or_default();
    if !b.is_empty() {
        cfg.ai.base_url = b;
    }
    let m = ask(&format!(
        "  {} [{}]: ",
        line(fa, "Chat model", "مدل چت"),
        cfg.ai.model
    ))
    .unwrap_or_default();
    if !m.is_empty() {
        cfg.ai.model = m;
    }
    let v = ask(&format!(
        "  {} [{}]: ",
        line(
            fa,
            "Vision model (Enter to keep)",
            "مدل بینایی (Enter برای حفظ مقدار)"
        ),
        if cfg.ai.vision_model.is_empty() {
            "-"
        } else {
            &cfg.ai.vision_model
        }
    ))
    .unwrap_or_default();
    if !v.is_empty() && v != "-" {
        cfg.ai.vision_model = v;
    }
    let k = ask(&line(
        fa,
        "  API key (leave blank to keep current): ",
        "  کلید API (خالی = حفظ کلید فعلی): ",
    ))
    .unwrap_or_default();
    if !k.is_empty() && !k.contains('•') {
        cfg.ai.api_key = k;
    }
    match cfg.save(cfg_path) {
        Ok(path) => println!(
            "\n{} {} {}",
            paint("32;1", "✓"),
            line(fa, "Configuration saved:", "تنظیمات ذخیره شد:"),
            path.display()
        ),
        Err(e) => println!("\n{} {e:#}", paint("31;1", "✗")),
    }
    pause(fa);
    Ok(())
}

fn run_dream_flow(cfg: &Config, lang: Lang) -> Result<()> {
    let fa = lang.is_fa();
    println!(
        "\n{}",
        paint(
            "1;36",
            &line(
                fa,
                "── Dream mode (overnight ideas) ──",
                "── حالت رویا (ایده‌های شبانه) ──"
            )
        )
    );
    let ws = ask(&line(
        fa,
        "  Workspace folder to scan (Enter = config/current): ",
        "  پوشه‌ی کاری برای اسکن (Enter = تنظیمات/جاری): ",
    ))
    .unwrap_or_default();
    let max = ask(&line(fa, "  Max tasks [4]: ", "  حداکثر تسک [۴]: ")).unwrap_or_default();
    let max_tasks = max.parse::<usize>().ok();
    let dry_ans = ask(&line(
        fa,
        "  Dry run only? (Y/n): ",
        "  فقط اجرای آزمایشی؟ (بله/خیر): ",
    ))
    .unwrap_or_default();
    let dry = !matches!(dry_ans.to_lowercase().as_str(), "n" | "no" | "خیر" | "0");
    let agent = if dry {
        String::new()
    } else {
        ask(&line(
            fa,
            "  Agent command (optional, e.g. claude -p \"{prompt}\"): ",
            "  دستور ایجنت (اختیاری، مثلاً claude -p \"{prompt}\"): ",
        ))
        .unwrap_or_default()
    };
    let opts = dream::DreamOptions {
        workspace: if ws.is_empty() { None } else { Some(ws) },
        until: None,
        duration: None,
        max_tasks,
        dry_run: dry,
        agent: if agent.is_empty() { None } else { Some(agent) },
        mock: false,
    };
    match dream::run_dream(cfg, opts, lang) {
        Ok(_) => {}
        Err(e) => println!("\n{} {e:#}", paint("31;1", "✗")),
    }
    pause(fa);
    Ok(())
}

/// Entry point used when `kumo` is launched without a subcommand in a TTY.
pub fn run_menu(cfg_path: Option<String>, lang_override: Option<String>) -> Result<()> {
    loop {
        let cfg = Config::load(cfg_path.as_deref()).unwrap_or_default();
        let lang = Lang::parse(lang_override.as_deref().unwrap_or(&cfg.language));
        let fa = lang.is_fa();
        show_banner(&cfg, lang);
        let c = |code: &str, s: &str| paint(code, s);
        let items: [(&str, &str, &str); 9] = [
            (
                "1",
                "Translate a manga / manhwa chapter",
                "ترجمه‌ی یک فصل مانگا / مانهوا",
            ),
            (
                "2",
                "Translate a whole series (folders / CBZ)",
                "ترجمه‌ی یک سری کامل (پوشه‌ها / CBZ)",
            ),
            (
                "3",
                "Translate a light novel / web novel (EPUB/TXT/MD)",
                "ترجمه‌ی رمان / وب‌نول (EPUB/TXT/MD)",
            ),
            (
                "4",
                "Open the Studio dashboard in your browser",
                "باز کردن داشبورد استودیو در مرورگر",
            ),
            (
                "5",
                "Run the offline demo (no API key needed)",
                "اجرای دموی آفلاین (بدون کلید API)",
            ),
            (
                "6",
                "Doctor — check API, fonts and setup",
                "دکتر — بررسی API، فونت‌ها و تنظیمات",
            ),
            (
                "7",
                "Setup wizard — API key, models, language",
                "راه‌اندازی سریع — کلید API، مدل‌ها، زبان",
            ),
            (
                "8",
                "Dream mode — ideas & overnight tasks",
                "حالت رویا — ایده‌ها و تسک‌های شبانه",
            ),
            ("0", "Exit", "خروج"),
        ];
        for (key, en, fa_txt) in items {
            println!(
                "   {}  {}",
                c("1;38;5;117", &format!("[{key}]")),
                line(fa, en, fa_txt)
            );
        }
        println!();
        let prompt = line(
            fa,
            "  Choose an option [Enter = 4 · Studio]: ",
            "  یک گزینه انتخاب کن [Enter = ۴ · استودیو]: ",
        );
        let Some(choice) = ask(&prompt) else {
            println!();
            return Ok(());
        };
        let choice = if choice.is_empty() {
            "4".to_string()
        } else {
            choice
        };
        match choice.as_str() {
            "1" => {
                let _ = run_translate_flow(&cfg, lang);
            }
            "2" => {
                let _ = run_series_flow(&cfg, lang);
            }
            "3" => {
                let _ = run_novel_flow(&cfg, lang);
            }
            "4" => {
                println!(
                    "\n  {}\n",
                    c(
                        "36",
                        &line(
                            fa,
                            "Starting KUMO Studio… keep this window open; press Ctrl+C to stop.",
                            "استودیوی کومو در حال اجراست… این پنجره را باز نگه دار؛ برای توقف Ctrl+C را بزن."
                        )
                    )
                );
                if let Err(e) = ui::run_ui(
                    cfg_path.clone(),
                    lang_override.clone(),
                    None,
                    "127.0.0.1",
                    true,
                ) {
                    println!("  {} {e:#}", c("31;1", "✗"));
                    pause(fa);
                }
            }
            "5" => {
                println!(
                    "\n{}",
                    c("1;36", &line(fa, "── Offline demo ──", "── دموی آفلاین ──"))
                );
                match pipeline::run_demo(&cfg, None, lang) {
                    Ok(()) => {}
                    Err(e) => println!("\n{} {e:#}", c("31;1", "✗")),
                }
                pause(fa);
            }
            "6" => {
                let ai_ans = ask(&line(
                    fa,
                    "  Also ask AI to diagnose? (y/N): ",
                    "  عیب‌یابی با هوش مصنوعی هم انجام شود؟ (بله/خیر): ",
                ))
                .unwrap_or_default();
                let ai = matches!(
                    ai_ans.to_lowercase().as_str(),
                    "y" | "yes" | "b" | "بله" | "1"
                );
                println!();
                if let Err(e) = doctor::run_doctor(&cfg, lang, ai, false, cfg_path.as_deref()) {
                    println!("\n{} {e:#}", c("31;1", "✗"));
                }
                pause(fa);
            }
            "7" => {
                let _ = run_setup_flow(cfg_path.as_deref(), lang);
            }
            "8" => {
                let _ = run_dream_flow(&cfg, lang);
            }
            "0" | "q" | "Q" | "exit" => return Ok(()),
            other => {
                println!(
                    "  {}",
                    c(
                        "33",
                        &line(
                            fa,
                            &format!("Unknown option: {other}"),
                            &format!("گزینه‌ی نامعتبر: {other}")
                        )
                    )
                );
            }
        }
    }
}

/// Small helper used by main for the first-run welcome when no config exists.
#[allow(dead_code)]
pub fn is_interactive() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colour_helpers_do_not_panic() {
        let _ = paint("1;36", "KUMO");
        assert!(line(true, "en", "فا") == "فا");
        assert!(line(false, "en", "فا") == "en");
        assert!(!crate::i18n::tr(Lang::En, "app.tagline").is_empty());
    }
}
