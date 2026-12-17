//! KUMO — bilingual AI-powered manga & manhwa translation studio (Rust).

mod ai;
mod annotate;
mod config;
mod doctor;
mod dream;
mod i18n;
mod model;
mod pdf;
mod pipeline;
mod render;
mod text;
mod translate;
mod ui;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::i18n::{tr, Lang};

#[derive(Parser)]
#[command(name = "kumo", version, about = "KUMO — AI-powered manga & manhwa translation studio / استودیوی ترجمه‌ی مانگا و مانهوا", long_about = None)]
struct Cli {
    /// Path to config.toml (default: ~/.kumo/config.toml or $KUMO_HOME/config.toml)
    #[arg(long, global = true)]
    config: Option<String>,
    /// UI language: en | fa
    #[arg(long, global = true)]
    lang: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create or update ~/.kumo/config.toml (API URL/key/model, language)
    Init {
        #[arg(long)]
        api_key: Option<String>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        vision_model: Option<String>,
        #[arg(long)]
        ui_lang: Option<String>,
        #[arg(long)]
        target_lang: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Show the active configuration (API key is redacted)
    Config {
        #[arg(long)]
        json: bool,
    },
    /// Run diagnostics, and optionally ask the configured AI to debug/improve your setup
    Doctor {
        #[arg(long)]
        ai: bool,
        #[arg(long)]
        json: bool,
    },
    /// Translate a chapter (folder of images, CBZ/ZIP archive, or a single image)
    Translate {
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Offline mock mode (no API calls)
        #[arg(long)]
        mock: bool,
        /// Ignore cached annotations/translations
        #[arg(long)]
        force: bool,
        #[arg(long)]
        no_end_page: bool,
        /// Only produce sidecar annotation JSON (no rendering)
        #[arg(long)]
        annotations_only: bool,
    },
    /// Render the offline demo chapter (no API key needed)
    Demo {
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Ask the configured AI assistant a question (optionally with a file as context)
    Ask {
        prompt: Vec<String>,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// List ideas mined from TODO / IDEAS / NOTES files and the pin queue
    Ideas {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Pin an idea for the next Dream night
    Pin { text: Vec<String> },
    /// Dream mode: turn unfinished notes/TODOs into specs and run an optional agent overnight
    Dream {
        #[arg(long)]
        workspace: Option<String>,
        /// Stop at local time HH:MM
        #[arg(long)]
        until: Option<String>,
        /// Time budget, e.g. 90m, 2h, 1h30m
        #[arg(long)]
        duration: Option<String>,
        #[arg(long)]
        max_tasks: Option<usize>,
        #[arg(long)]
        dry_run: bool,
        /// External agent command ({prompt} is replaced with the task prompt, {prompt_file} with PROMPT.md)
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        mock: bool,
    },
    /// Show the latest morning report, or REPORT.md from a dream folder
    Report {
        #[arg(long)]
        dir: Option<String>,
    },
    /// Open the bilingual local web dashboard
    Ui {
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
    },
}

fn load_cfg(cli: &Cli) -> Result<(Config, Lang)> {
    let cfg = Config::load(cli.config.as_deref())?;
    let lang = Lang::parse(cli.lang.as_deref().unwrap_or(&cfg.language));
    Ok((cfg, lang))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("[kumo] error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match &cli.cmd {
        Cmd::Init {
            api_key,
            base_url,
            model,
            vision_model,
            ui_lang,
            target_lang,
            force,
        } => {
            let lang_arg = cli.lang.clone();
            let cfg_path = Config::resolve_path(cli.config.as_deref());
            let existed = cfg_path.exists();
            let (path, created) = Config::init_file(cli.config.as_deref(), *force)?;
            let mut cfg = Config::load(cli.config.as_deref())?;
            let mut changed = created;
            if let Some(v) = api_key {
                cfg.ai.api_key = v.clone();
                changed = true;
            }
            if let Some(v) = base_url {
                cfg.ai.base_url = v.clone();
                changed = true;
            }
            if let Some(v) = model {
                cfg.ai.model = v.clone();
                changed = true;
            }
            if let Some(v) = vision_model {
                cfg.ai.vision_model = v.clone();
                changed = true;
            }
            if let Some(v) = target_lang {
                cfg.target_language = v.clone();
                changed = true;
            }
            if let Some(v) = ui_lang.clone().or_else(|| lang_arg.clone()) {
                cfg.language = v;
                changed = true;
            }
            if changed {
                cfg.save(cli.config.as_deref())?;
            }
            let lang = Lang::parse(&cfg.language);
            if created {
                println!("✓ {}: {}", tr(lang, "config.created"), path.display());
            } else if changed {
                println!("✓ {}: {}", tr(lang, "config.saved"), path.display());
            } else if existed {
                println!(
                    "[{}] {}: {}",
                    tr(lang, "common.info"),
                    tr(lang, "config.exists"),
                    path.display()
                );
            }
            println!("  {}", tr(lang, "config.path"));
            println!(
                "  api_key: {}",
                if cfg.ai.api_key.trim().is_empty() {
                    tr(lang, "common.not_set")
                } else {
                    "••••••••"
                }
            );
            println!("  base_url: {}", cfg.ai.base_url);
            println!(
                "  model: {}   vision_model: {}",
                cfg.ai.model,
                if cfg.ai.vision_model.trim().is_empty() {
                    tr(lang, "common.not_set")
                } else {
                    cfg.ai.vision_model.as_str()
                }
            );
            println!(
                "  language: {}   target_language: {}",
                cfg.language, cfg.target_language
            );
            println!("\n  Next: kumo doctor  •  kumo demo  •  kumo ui");
        }
        Cmd::Config { json } => {
            let cfg = Config::load(cli.config.as_deref())?;
            let path = Config::resolve_path(cli.config.as_deref());
            if *json {
                println!("{}", serde_json::to_string_pretty(&cfg.public_json())?);
            } else {
                println!("# {}", path.display());
                let mut red = cfg.clone();
                if !red.ai.api_key.trim().is_empty() {
                    red.ai.api_key = "••••••••".into();
                }
                println!("{}", toml::to_string_pretty(&red)?);
            }
        }
        Cmd::Doctor { ai, json } => {
            let (cfg, lang) = load_cfg(&cli)?;
            doctor::run_doctor(&cfg, lang, *ai, *json, cli.config.as_deref())?;
        }
        Cmd::Translate {
            input,
            output,
            mock,
            force,
            no_end_page,
            annotations_only,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let opts = pipeline::TranslateOptions {
                input: input.clone(),
                output: output.clone(),
                mock: *mock,
                force: *force,
                no_end_page: *no_end_page,
                annotations_only: *annotations_only,
            };
            pipeline::run_translate(&cfg, opts, lang)?;
        }
        Cmd::Demo { output } => {
            let (cfg, lang) = load_cfg(&cli)?;
            pipeline::run_demo(&cfg, output.clone(), lang)?;
        }
        Cmd::Ask { prompt, file } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let mut text = prompt.join(" ");
            if let Some(f) = file {
                let content = std::fs::read_to_string(f)
                    .map_err(|e| anyhow!("reading {}: {e}", f.display()))?;
                text.push_str("\n\n--- context file: ");
                text.push_str(&f.display().to_string());
                text.push_str(" ---\n");
                text.push_str(&content);
            }
            if text.trim().is_empty() {
                return Err(anyhow!("{}", tr(lang, "ask.empty")));
            }
            let client = AiClient::from_config(&cfg, false)
                .map_err(|e| anyhow!("{}\n{e}", tr(lang, "pipeline.api_missing")))?;
            let lang_name = if lang.is_fa() { "Persian" } else { "English" };
            let system = format!("You are KUMO Assistant, the AI companion inside the KUMO manga/manhwa translation studio. Answer clearly and practically in {lang_name}. Help with configuration, translation quality, debugging and development ideas.");
            println!("[kumo] {}", tr(lang, "ask.thinking"));
            let reply = client.chat(&[msg_system(&system), msg_user(&text)])?;
            println!("\n{}\n", reply.trim());
        }
        Cmd::Ideas { workspace, json } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let ideas = dream::mine_ideas(&cfg, workspace.as_deref());
            if *json {
                println!("{}", serde_json::to_string_pretty(&ideas)?);
            } else if ideas.is_empty() {
                println!("{}", tr(lang, "ideas.none"));
            } else {
                println!("{} ({})", tr(lang, "ideas.title"), ideas.len());
                for (i, idea) in ideas.iter().enumerate() {
                    println!(
                        "{:2}. [{}] {}  —  {}",
                        i + 1,
                        idea.score,
                        idea.title,
                        idea.source
                    );
                }
            }
        }
        Cmd::Pin { text } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let t = text.join(" ").trim().to_string();
            if t.is_empty() {
                return Err(anyhow!("empty idea"));
            }
            let q = Config::home_path("queue.md");
            if let Some(p) = q.parent() {
                std::fs::create_dir_all(p)?;
            }
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&q)?;
            writeln!(f, "- {t}")?;
            let _ = cfg;
            println!("✓ {}: {}", tr(lang, "pin.saved"), q.display());
        }
        Cmd::Dream {
            workspace,
            until,
            duration,
            max_tasks,
            dry_run,
            agent,
            mock,
        } => {
            let (cfg, lang) = load_cfg(&cli)?;
            let opts = dream::DreamOptions {
                workspace: workspace.clone(),
                until: until.clone(),
                duration: duration.clone(),
                max_tasks: *max_tasks,
                dry_run: *dry_run,
                agent: agent.clone(),
                mock: *mock,
            };
            let res = dream::run_dream(&cfg, opts, lang)?;
            if !res.tasks.is_empty() {
                println!(
                    "  {}: {} ({} task(s))",
                    tr(lang, "dream.title"),
                    res.day_dir.display(),
                    res.tasks.len()
                );
            }
            if !res.report_path.as_os_str().is_empty() {
                println!(
                    "  {}: {}",
                    tr(lang, "dream.report"),
                    res.report_path.display()
                );
            } else {
                println!("  {}: {}", tr(lang, "dream.ideas_found"), res.ideas_count);
            }
        }
        Cmd::Report { dir } => {
            let (_, lang) = load_cfg(&cli)?;
            let found = if let Some(d) = dir {
                let p = PathBuf::from(d);
                let rp = if p.is_dir() { p.join("REPORT.md") } else { p };
                std::fs::read_to_string(&rp).ok().map(|txt| (rp, txt))
            } else {
                dream::latest_report()
            };
            match found {
                Some((path, txt)) => {
                    println!("# {}\n\n{}", path.display(), txt);
                }
                None => println!("{}", tr(lang, "report.none")),
            }
        }
        Cmd::Ui { port, host } => {
            let (_, lang) = load_cfg(&cli)?;
            ui::run_ui(cli.config.clone(), cli.lang.clone(), *port, host)?;
            let _ = lang;
        }
    }
    Ok(())
}
