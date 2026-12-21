//! KUMO configuration: TOML file in ~/.kumo/config.toml (or $KUMO_HOME), env overrides, safe JSON view.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const CONFIG_TEMPLATE: &str = r#"# KUMO configuration (English / فارسی)
# UI language: "en" or "fa"
language = "en"
# Target translation language. Persian ("fa") gets the full colloquial KUMO style.
target_language = "fa"

[ai]
# Any OpenAI-compatible endpoint works (DeepSeek, OpenRouter, OpenAI, local vLLM/Ollama, ...)
base_url = "https://api.deepseek.com/v1"
api_key = ""
model = "deepseek-chat"
# Optional multimodal model used to read bubbles/OCR from page images. Leave empty if unused.
vision_model = ""
temperature = 0.4
max_tokens = 8192
timeout_secs = 240
vision_max_side = 1100
# Parallel vision requests when pre-reading pages (1-4); 2 is a safe default
vision_concurrency = 2
# Disable hidden reasoning tokens on thinking-capable models (sends `thinking: {type: disabled}`)
disable_thinking = false

[style]
tone = "colloquial"
review = false
# When a translation overflows its bubble even at minimum size, ask AI for a shorter phrasing once
auto_shorten = true
# Translation quality mode: "fast" (draft only), "balanced" (draft + QA repair, default),
# "high" (full editor review + QA repair), "ultra" (review + critique/revise + 2 QA repair rounds)
quality = "balanced"
# Extra series-specific style rules (list of strings)
extra_rules = []
# Glossary applied to every translation (source = target)
[style.glossary]
# "Dungeon" = "سیاه‌چاله"
# "Solo Leveling" = "سولو لولینگ"

[render]
quality = 92
max_width = 900
end_page = true

[output]
# Final artifacts written by `kumo translate` / `kumo series`:
# "pdf" (main high-quality PDF), "cbz" (with ComicInfo.xml), "pages" (rendered JPG pages),
# "long" (merged tall webtoon strip images; splits at 45000px)
formats = ["pdf", "cbz", "pages"]

[novel]
# Light novel / web novel outputs: "pdf", "epub", "md", "txt", "pages"
formats = ["pdf", "epub", "md"]
page_width = 1240
page_height = 1754
margin = 110
font_size = 38.0
line_height = 1.9
quality = 90
cover = true
page_numbers = true
author = ""

[branding]
team_name = "KUMO"
channel = ""
creator = ""
end_page_title = "به ما بپیوندید"
end_page_image = ""
end_page_note = ""

[dream]
# Workspace scanned for TODO / IDEAS / NOTES files (empty = current directory)
workspace = ""
max_tasks = 4
run_minutes = 45
use_ai_picker = true
agent_command = ""
sources = []

[ui]
port = 8787
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "d_lang")]
    pub language: String,
    #[serde(default = "d_target")]
    pub target_language: String,
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub style: StyleConfig,
    #[serde(default)]
    pub render: RenderConfig,
    #[serde(default)]
    pub output: OutputConfig,
    #[serde(default)]
    pub novel: NovelConfig,
    #[serde(default)]
    pub branding: BrandingConfig,
    #[serde(default)]
    pub dream: DreamConfig,
    #[serde(default)]
    pub ui: UiConfig,
}

fn d_lang() -> String {
    "en".into()
}
fn d_target() -> String {
    "fa".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiConfig {
    #[serde(default = "d_base")]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "d_model")]
    pub model: String,
    #[serde(default)]
    pub vision_model: String,
    #[serde(default = "d_temp")]
    pub temperature: f64,
    #[serde(default = "d_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "d_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "d_vision_side")]
    pub vision_max_side: u32,
    #[serde(default = "d_vision_conc")]
    pub vision_concurrency: u32,
    /// Send `"thinking": {"type": "disabled"}` for models that otherwise spend hidden
    /// reasoning tokens on every call (e.g. DeepSeek V4.1 Flash on tokenrouter).
    #[serde(default)]
    pub disable_thinking: bool,
}
fn d_base() -> String {
    "https://api.deepseek.com/v1".into()
}
fn d_model() -> String {
    "deepseek-chat".into()
}
fn d_temp() -> f64 {
    0.4
}
fn d_max_tokens() -> u32 {
    8192
}
fn d_timeout() -> u64 {
    240
}
fn d_vision_side() -> u32 {
    1100
}
fn d_vision_conc() -> u32 {
    2
}
impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: d_base(),
            api_key: String::new(),
            model: d_model(),
            vision_model: String::new(),
            temperature: d_temp(),
            max_tokens: d_max_tokens(),
            timeout_secs: d_timeout(),
            vision_max_side: d_vision_side(),
            vision_concurrency: d_vision_conc(),
            disable_thinking: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyleConfig {
    #[serde(default = "d_tone")]
    pub tone: String,
    #[serde(default)]
    pub review: bool,
    #[serde(default = "d_true")]
    pub auto_shorten: bool,
    #[serde(default = "d_quality_mode")]
    pub quality: String,
    #[serde(default)]
    pub glossary: BTreeMap<String, String>,
    #[serde(default)]
    pub extra_rules: Vec<String>,
}
fn d_tone() -> String {
    "colloquial".into()
}
fn d_quality_mode() -> String {
    "balanced".into()
}
impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            tone: d_tone(),
            review: false,
            auto_shorten: true,
            quality: d_quality_mode(),
            glossary: BTreeMap::new(),
            extra_rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderConfig {
    #[serde(default = "d_quality")]
    pub quality: u8,
    #[serde(default = "d_width")]
    pub max_width: u32,
    #[serde(default = "d_true")]
    pub end_page: bool,
    /// Typography preset based on the story's genre/tone: "manhwa" (default),
    /// "manga" (tighter lines, stronger busy-art halo) or "literary" (softer regular body).
    #[serde(default)]
    pub style_preset: String,
    /// Allow slight horizontal condensing to keep long bubble text readable at a larger size.
    #[serde(default = "d_true")]
    pub auto_condense: bool,
    #[serde(default = "d_min_hscale")]
    pub min_hscale: f32,
    #[serde(default = "d_max_lines_normal")]
    pub max_lines_normal: usize,
    /// Use red/display coloured styling for shouts & profanity. Disable for consistent black
    /// manga lettering where all dialogue is uppercase.
    #[serde(default = "d_true")]
    pub colored_shouts: bool,
}
fn d_quality() -> u8 {
    92
}
fn d_width() -> u32 {
    900
}
fn d_true() -> bool {
    true
}
fn d_min_hscale() -> f32 {
    0.88
}
fn d_max_lines_normal() -> usize {
    8
}
impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            quality: d_quality(),
            max_width: d_width(),
            end_page: true,
            style_preset: String::new(),
            auto_condense: true,
            min_hscale: d_min_hscale(),
            max_lines_normal: d_max_lines_normal(),
            colored_shouts: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputConfig {
    #[serde(default = "d_formats")]
    pub formats: Vec<String>,
}
fn d_formats() -> Vec<String> {
    vec!["pdf".into(), "cbz".into(), "pages".into()]
}
impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            formats: d_formats(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NovelConfig {
    #[serde(default = "d_novel_formats")]
    pub formats: Vec<String>,
    #[serde(default = "d_novel_pw")]
    pub page_width: u32,
    #[serde(default = "d_novel_ph")]
    pub page_height: u32,
    #[serde(default = "d_novel_margin")]
    pub margin: u32,
    #[serde(default = "d_novel_font")]
    pub font_size: f32,
    #[serde(default = "d_novel_lh")]
    pub line_height: f32,
    #[serde(default = "d_novel_quality")]
    pub quality: u8,
    #[serde(default = "d_true")]
    pub cover: bool,
    #[serde(default = "d_true")]
    pub page_numbers: bool,
    #[serde(default)]
    pub author: String,
}
fn d_novel_formats() -> Vec<String> {
    vec!["pdf".into(), "epub".into(), "md".into()]
}
fn d_novel_pw() -> u32 {
    1240
}
fn d_novel_ph() -> u32 {
    1754
}
fn d_novel_margin() -> u32 {
    110
}
fn d_novel_font() -> f32 {
    38.0
}
fn d_novel_lh() -> f32 {
    1.9
}
fn d_novel_quality() -> u8 {
    90
}
impl Default for NovelConfig {
    fn default() -> Self {
        Self {
            formats: d_novel_formats(),
            page_width: d_novel_pw(),
            page_height: d_novel_ph(),
            margin: d_novel_margin(),
            font_size: d_novel_font(),
            line_height: d_novel_lh(),
            quality: d_novel_quality(),
            cover: true,
            page_numbers: true,
            author: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrandingConfig {
    #[serde(default = "d_team")]
    pub team_name: String,
    #[serde(default = "d_channel")]
    pub channel: String,
    #[serde(default = "d_creator")]
    pub creator: String,
    #[serde(default = "d_join")]
    pub end_page_title: String,
    #[serde(default)]
    pub end_page_image: String,
    #[serde(default)]
    pub end_page_note: String,
}
fn d_team() -> String {
    "KUMO".into()
}
fn d_channel() -> String {
    String::new()
}
fn d_creator() -> String {
    String::new()
}
fn d_join() -> String {
    "به ما بپیوندید".into()
}
impl Default for BrandingConfig {
    fn default() -> Self {
        Self {
            team_name: d_team(),
            channel: d_channel(),
            creator: d_creator(),
            end_page_title: d_join(),
            end_page_image: String::new(),
            end_page_note: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DreamConfig {
    #[serde(default)]
    pub workspace: String,
    #[serde(default = "d_tasks")]
    pub max_tasks: usize,
    #[serde(default = "d_run_min")]
    pub run_minutes: u64,
    #[serde(default = "d_true")]
    pub use_ai_picker: bool,
    #[serde(default)]
    pub agent_command: String,
    #[serde(default)]
    pub sources: Vec<String>,
}
fn d_tasks() -> usize {
    4
}
fn d_run_min() -> u64 {
    45
}
impl Default for DreamConfig {
    fn default() -> Self {
        Self {
            workspace: String::new(),
            max_tasks: d_tasks(),
            run_minutes: d_run_min(),
            use_ai_picker: true,
            agent_command: String::new(),
            sources: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "d_port")]
    pub port: u16,
}
fn d_port() -> u16 {
    8787
}
impl Default for UiConfig {
    fn default() -> Self {
        Self { port: d_port() }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: d_lang(),
            target_language: d_target(),
            ai: AiConfig::default(),
            style: StyleConfig {
                tone: d_tone(),
                review: false,
                auto_shorten: true,
                quality: d_quality_mode(),
                glossary: BTreeMap::new(),
                extra_rules: vec![],
            },
            render: RenderConfig::default(),
            output: OutputConfig::default(),
            novel: NovelConfig::default(),
            branding: BrandingConfig::default(),
            dream: DreamConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

impl Config {
    pub fn home_dir() -> PathBuf {
        if let Ok(v) = std::env::var("KUMO_HOME") {
            if !v.trim().is_empty() {
                return PathBuf::from(v);
            }
        }
        if let Some(home) = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()) {
            return home.join(".kumo");
        }
        PathBuf::from(".kumo")
    }

    pub fn default_path() -> PathBuf {
        Self::home_dir().join("config.toml")
    }

    pub fn resolve_path(explicit: Option<&str>) -> PathBuf {
        match explicit {
            Some(p) if !p.trim().is_empty() => {
                let pb = PathBuf::from(p);
                if pb.is_absolute() {
                    pb
                } else {
                    std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join(pb)
                }
            }
            _ => Self::default_path(),
        }
    }

    /// Load the config file without applying environment overrides.
    /// Used when saving edits from the dashboard so env-only secrets (KUMO_API_KEY) are never
    /// accidentally written to disk.
    pub fn load_disk(explicit: Option<&str>) -> Result<Self> {
        let path = Self::resolve_path(explicit);
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("reading {}", path.display()))?;
            toml::from_str::<Config>(&text).with_context(|| format!("parsing {}", path.display()))
        } else {
            Ok(Config::default())
        }
    }

    pub fn load(explicit: Option<&str>) -> Result<Self> {
        let mut cfg = Self::load_disk(explicit)?;
        cfg.apply_env();
        Ok(cfg)
    }

    fn apply_env(&mut self) {
        fn env(keys: &[&str]) -> Option<String> {
            for k in keys {
                if let Ok(v) = std::env::var(k) {
                    if !v.trim().is_empty() {
                        return Some(v);
                    }
                }
            }
            None
        }
        if let Some(v) = env(&["KUMO_API_KEY", "OPENAI_API_KEY"]) {
            self.ai.api_key = v;
        }
        if let Some(v) = env(&["KUMO_BASE_URL", "OPENAI_BASE_URL"]) {
            self.ai.base_url = v;
        }
        if let Some(v) = env(&["KUMO_MODEL"]) {
            self.ai.model = v;
        }
        if let Some(v) = env(&["KUMO_VISION_MODEL"]) {
            self.ai.vision_model = v;
        }
        if let Some(v) = env(&["KUMO_TARGET_LANG"]) {
            self.target_language = v;
        }
        if let Some(v) = env(&["KUMO_LANG"]) {
            self.language = v;
        }
    }

    pub fn save(&self, explicit: Option<&str>) -> Result<PathBuf> {
        let path = Self::resolve_path(explicit);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self).context("serialising config")?;
        crate::util::write_atomic_str(&path, &text)
            .with_context(|| format!("writing {}", path.display()))?;
        Ok(path)
    }

    pub fn init_file(explicit: Option<&str>, force: bool) -> Result<(PathBuf, bool)> {
        let path = Self::resolve_path(explicit);
        if path.exists() && !force {
            return Ok((path, false));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        crate::util::write_atomic_str(&path, CONFIG_TEMPLATE)?;
        Ok((path, true))
    }

    /// JSON-safe view for the dashboard (never exposes the API key).
    pub fn public_json(&self) -> serde_json::Value {
        let mut ai = serde_json::to_value(&self.ai).unwrap_or_default();
        if let Some(obj) = ai.as_object_mut() {
            obj.insert(
                "api_key".into(),
                serde_json::Value::String(if self.ai.api_key.trim().is_empty() {
                    "".into()
                } else {
                    "••••••••".into()
                }),
            );
            obj.insert(
                "has_key".into(),
                serde_json::Value::Bool(!self.ai.api_key.trim().is_empty()),
            );
        }
        serde_json::json!({
            "language": self.language,
            "target_language": self.target_language,
            "ai": ai,
            "style": self.style,
            "render": self.render,
            "output": self.output,
            "novel": self.novel,
            "branding": self.branding,
            "dream": self.dream,
            "ui": self.ui,
        })
    }

    pub fn home_path(rel: &str) -> PathBuf {
        Self::home_dir().join(rel)
    }
}

pub fn ensure_dir(p: &Path) -> Result<()> {
    std::fs::create_dir_all(p).with_context(|| format!("creating {}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn template_parses_and_redacts() {
        let cfg: Config = toml::from_str(CONFIG_TEMPLATE).expect("template must be valid TOML");
        assert_eq!(cfg.target_language, "fa");
        assert_eq!(cfg.branding.channel, "");
        let mut c2 = cfg.clone();
        c2.ai.api_key = "secret".into();
        let j = c2.public_json();
        assert_eq!(j["ai"]["has_key"], true);
        assert_ne!(j["ai"]["api_key"], "secret");
    }
}
