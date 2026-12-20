//! Local bilingual web dashboard (tiny_http, zero external web assets).
//!
//! Every request runs on its own thread so slow AI calls never block job polling.
//! The dashboard can edit settings/glossary, start/cancel translation & dream jobs, inspect live
//! logs, preview rendered pages and download the produced PDF/CBZ.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::doctor::collect_report;
use crate::dream::{latest_report, mine_ideas};
use crate::i18n::{tr, Lang};
use crate::novel;
use crate::pipeline;
use crate::text::{FONT_LALEZAR, FONT_VAZIR_REGULAR};
use crate::tm::TranslationMemory;
use crate::util::write_atomic_str;

struct Job {
    kind: String,
    status: String,
    log_path: PathBuf,
    child: Option<Child>,
    started: String,
    finished: Option<String>,
    label: String,
    output: Option<PathBuf>,
}

struct State {
    cfg_path: Option<String>,
    lang_override: Option<String>,
    jobs: Mutex<HashMap<String, Job>>,
    seq: AtomicU64,
}

fn header(name: &str, value: &str) -> tiny_http::Header {
    tiny_http::Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn respond_json(req: tiny_http::Request, status: u16, v: &Value) {
    let body = v.to_string();
    let resp = tiny_http::Response::from_string(body)
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"));
    let _ = req.respond(resp);
}

fn respond_text(req: tiny_http::Request, status: u16, content_type: &str, body: &[u8]) {
    let resp = tiny_http::Response::from_data(body.to_vec())
        .with_status_code(status)
        .with_header(header("Content-Type", content_type))
        .with_header(header("Cache-Control", "no-store"));
    let _ = req.respond(resp);
}

fn read_body(req: &mut tiny_http::Request) -> String {
    let mut s = String::new();
    let _ = req.as_reader().read_to_string(&mut s);
    s
}

fn tail_file(path: &Path, max_bytes: usize) -> String {
    let Ok(txt) = std::fs::read_to_string(path) else {
        return String::new();
    };
    if txt.len() <= max_bytes {
        return txt;
    }
    let start = txt.len() - max_bytes;
    let mut idx = start;
    while idx < txt.len() && !txt.is_char_boundary(idx) {
        idx += 1;
    }
    format!("…{}", &txt[idx..])
}

fn lang_of(cfg: &Config, override_lang: Option<&str>) -> Lang {
    Lang::parse(override_lang.unwrap_or(&cfg.language))
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_query(q: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for kv in q.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            m.insert(url_decode(k), url_decode(v));
        }
    }
    m
}

fn now_time() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn refresh_jobs(map: &mut HashMap<String, Job>) {
    for job in map.values_mut() {
        if job.status != "running" {
            continue;
        }
        let Some(child) = job.child.as_mut() else {
            continue;
        };
        match child.try_wait() {
            Ok(Some(st)) => {
                job.status = if st.success() {
                    "done".into()
                } else {
                    format!("failed (code {})", st.code().unwrap_or(-1))
                };
                job.finished = Some(now_time());
                job.child = None;
            }
            Ok(None) => {}
            Err(_) => {
                job.status = "unknown".into();
                job.child = None;
            }
        }
    }
}

fn job_json(id: &str, j: &Job, with_log: bool) -> Value {
    let mut v = json!({
        "id": id,
        "kind": j.kind,
        "status": j.status,
        "started": j.started,
        "finished": j.finished,
        "label": j.label,
        "output": j.output.as_ref().map(|p| p.display().to_string()),
    });
    if with_log {
        v["log"] = Value::String(tail_file(&j.log_path, 60_000));
    }
    v
}

fn content_type_for(name: &str) -> &'static str {
    match Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        Some("cbz") | Some("zip") => "application/vnd.comicbook+zip",
        Some("epub") => "application/epub+zip",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("xml") => "application/xml; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn safe_dir_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn set_str(dst: &mut String, v: &Value, key: &str) {
    if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
        *dst = s.trim().to_string();
    }
}

fn set_bool(dst: &mut bool, v: &Value, key: &str) {
    if let Some(b) = v.get(key).and_then(|x| x.as_bool()) {
        *dst = b;
    }
}

fn apply_config_patch(cfg: &mut Config, v: &Value) -> Result<()> {
    if let Some(t) = v.get("target_language").and_then(|x| x.as_str()) {
        let t = t.trim();
        if !t.is_empty() && t.len() <= 16 {
            cfg.target_language = t.to_string();
        }
    }
    if let Some(l) = v.get("language").and_then(|x| x.as_str()) {
        let l = l.trim();
        if l == "en" || l == "fa" {
            cfg.language = l.to_string();
        }
    }
    if let Some(ai) = v.get("ai") {
        set_str(&mut cfg.ai.base_url, ai, "base_url");
        set_str(&mut cfg.ai.model, ai, "model");
        set_str(&mut cfg.ai.vision_model, ai, "vision_model");
        if let Some(k) = ai.get("api_key").and_then(|x| x.as_str()) {
            let k = k.trim();
            // masked placeholder or empty means "keep the existing key"
            if !k.is_empty() && !k.contains('•') && k != "********" {
                cfg.ai.api_key = k.to_string();
            }
        }
        if let Some(f) = ai.get("temperature").and_then(|x| x.as_f64()) {
            cfg.ai.temperature = f.clamp(0.0, 1.5);
        }
        if let Some(n) = ai.get("max_tokens").and_then(|x| x.as_u64()) {
            cfg.ai.max_tokens = n.clamp(256, 65_536) as u32;
        }
        if let Some(n) = ai.get("timeout_secs").and_then(|x| x.as_u64()) {
            cfg.ai.timeout_secs = n.clamp(10, 1200);
        }
        if let Some(n) = ai.get("vision_max_side").and_then(|x| x.as_u64()) {
            cfg.ai.vision_max_side = n.clamp(480, 2400) as u32;
        }
        if let Some(n) = ai.get("vision_concurrency").and_then(|x| x.as_u64()) {
            cfg.ai.vision_concurrency = n.clamp(1, 4) as u32;
        }
    }
    if let Some(st) = v.get("style") {
        set_str(&mut cfg.style.tone, st, "tone");
        set_bool(&mut cfg.style.review, st, "review");
        set_bool(&mut cfg.style.auto_shorten, st, "auto_shorten");
        if let Some(q) = st.get("quality").and_then(|x| x.as_str()) {
            let q = q.trim().to_lowercase();
            if ["fast", "balanced", "high", "ultra"].contains(&q.as_str()) {
                cfg.style.quality = q;
            }
        }
        if let Some(rules) = st.get("extra_rules").and_then(|x| x.as_array()) {
            cfg.style.extra_rules = rules
                .iter()
                .filter_map(|r| r.as_str())
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .take(40)
                .collect();
        }
    }
    if let Some(r) = v.get("render") {
        if let Some(n) = r.get("quality").and_then(|x| x.as_u64()) {
            cfg.render.quality = n.clamp(40, 100) as u8;
        }
        if let Some(n) = r.get("max_width").and_then(|x| x.as_u64()) {
            cfg.render.max_width = n.clamp(400, 4000) as u32;
        }
        set_bool(&mut cfg.render.end_page, r, "end_page");
    }
    if let Some(b) = v.get("branding") {
        set_str(&mut cfg.branding.team_name, b, "team_name");
        set_str(&mut cfg.branding.channel, b, "channel");
        set_str(&mut cfg.branding.creator, b, "creator");
        set_str(&mut cfg.branding.end_page_title, b, "end_page_title");
        set_str(&mut cfg.branding.end_page_image, b, "end_page_image");
        set_str(&mut cfg.branding.end_page_note, b, "end_page_note");
    }
    if let Some(d) = v.get("dream") {
        set_str(&mut cfg.dream.workspace, d, "workspace");
        set_str(&mut cfg.dream.agent_command, d, "agent_command");
        set_bool(&mut cfg.dream.use_ai_picker, d, "use_ai_picker");
        if let Some(n) = d.get("max_tasks").and_then(|x| x.as_u64()) {
            cfg.dream.max_tasks = n.clamp(1, 12) as usize;
        }
        if let Some(n) = d.get("run_minutes").and_then(|x| x.as_u64()) {
            cfg.dream.run_minutes = n.clamp(1, 720);
        }
    }
    if let Some(o) = v.get("output") {
        if let Some(f) = parse_formats_value(o.get("formats")) {
            cfg.output.formats = f;
        }
    }
    if let Some(n) = v.get("novel") {
        if let Some(f) = parse_formats_value(n.get("formats")) {
            cfg.novel.formats = f;
        }
        if let Some(x) = n.get("page_width").and_then(|x| x.as_u64()) {
            cfg.novel.page_width = x.clamp(600, 3000) as u32;
        }
        if let Some(x) = n.get("page_height").and_then(|x| x.as_u64()) {
            cfg.novel.page_height = x.clamp(800, 4000) as u32;
        }
        if let Some(x) = n.get("margin").and_then(|x| x.as_u64()) {
            cfg.novel.margin = x.clamp(30, 400) as u32;
        }
        if let Some(x) = n.get("font_size").and_then(|x| x.as_f64()) {
            cfg.novel.font_size = x.clamp(14.0, 96.0) as f32;
        }
        if let Some(x) = n.get("line_height").and_then(|x| x.as_f64()) {
            cfg.novel.line_height = x.clamp(1.2, 3.0) as f32;
        }
        if let Some(x) = n.get("quality").and_then(|x| x.as_u64()) {
            cfg.novel.quality = x.clamp(40, 100) as u8;
        }
        set_bool(&mut cfg.novel.cover, n, "cover");
        set_bool(&mut cfg.novel.page_numbers, n, "page_numbers");
        set_str(&mut cfg.novel.author, n, "author");
    }
    if cfg.ai.base_url.trim().is_empty() || cfg.ai.model.trim().is_empty() {
        anyhow::bail!("base_url and model cannot be empty");
    }
    Ok(())
}

/// Parse a formats value from JSON: either "pdf,cbz" or ["pdf","cbz"].
fn parse_formats_value(v: Option<&Value>) -> Option<Vec<String>> {
    let v = v?;
    let list: Vec<String> = if let Some(s) = v.as_str() {
        s.split([',', ' ', ';'])
            .map(|x| x.trim().to_lowercase())
            .filter(|x| !x.is_empty())
            .collect()
    } else {
        let arr = v.as_array()?;
        arr.iter()
            .filter_map(|x| x.as_str())
            .map(|x| x.trim().to_lowercase())
            .filter(|x| !x.is_empty())
            .collect()
    };
    if list.is_empty() {
        None
    } else {
        Some(list)
    }
}

fn command_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| {
            std::env::split_paths(&paths).any(|d| {
                let p = d.join(name);
                p.is_file()
            })
        })
        .unwrap_or(false)
}

/// Show a native OS dialog (Windows PowerShell, macOS osascript, Linux zenity/kdialog) and return
/// the picked path. `Ok(None)` means the user cancelled.
fn pick_native_path(mode: &str) -> Result<Option<String>> {
    let mode = if mode == "image" {
        "image"
    } else if mode == "file" {
        "file"
    } else {
        "folder"
    };
    let output = if cfg!(target_os = "windows") {
        let script = match mode {
            "folder" => "Add-Type -AssemblyName System.Windows.Forms | Out-Null; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = 'KUMO - Select folder'; $d.ShowNewFolderButton = $true; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.SelectedPath) }".to_string(),
            "image" => "Add-Type -AssemblyName System.Windows.Forms | Out-Null; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = 'KUMO - Select image'; $d.Filter = 'Images (*.jpg;*.jpeg;*.png;*.webp)|*.jpg;*.jpeg;*.png;*.webp|All files (*.*)|*.*'; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.FileName) }".to_string(),
            _ => "Add-Type -AssemblyName System.Windows.Forms | Out-Null; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = 'KUMO - Select file'; $d.Filter = 'Supported files (*.cbz;*.zip;*.epub;*.txt;*.md;*.html;*.xhtml;*.jpg;*.jpeg;*.png;*.webp;*.toml)|*.cbz;*.zip;*.epub;*.txt;*.md;*.html;*.xhtml;*.jpg;*.jpeg;*.png;*.webp;*.toml|All files (*.*)|*.*'; if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { [Console]::Out.Write($d.FileName) }".to_string(),
        };
        let mut result: Option<std::process::Output> = None;
        let mut last_err = None;
        for prog in ["powershell", "pwsh"] {
            match Command::new(prog)
                .args(["-NoProfile", "-STA", "-Command", &script])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            {
                Ok(o) => {
                    result = Some(o);
                    break;
                }
                Err(e) => last_err = Some(format!("{prog}: {e}")),
            }
        }
        match result {
            Some(o) => o,
            None => anyhow::bail!(
                "could not launch PowerShell for the file dialog ({})",
                last_err.unwrap_or_default()
            ),
        }
    } else if cfg!(target_os = "macos") {
        let script = match mode {
            "folder" => {
                "POSIX path of (choose folder with prompt \"KUMO - Select folder\")".to_string()
            }
            _ => "POSIX path of (choose file with prompt \"KUMO - Select file\")".to_string(),
        };
        Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .context("running osascript")?
    } else if command_exists("zenity") {
        let mut cmd = Command::new("zenity");
        cmd.arg("--file-selection").arg("--title=KUMO");
        match mode {
            "folder" => {
                cmd.arg("--directory");
            }
            "image" => {
                cmd.args([
                    "--file-filter=Images (*.jpg;*.jpeg;*.png;*.webp) | *.jpg *.jpeg *.png *.webp",
                ]);
            }
            _ => {
                cmd.args(["--file-filter=Supported files | *.cbz *.zip *.epub *.txt *.md *.html *.xhtml *.jpg *.jpeg *.png *.webp *.toml", "--file-filter=All files | *"]);
            }
        }
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .context("running zenity")?
    } else if command_exists("kdialog") {
        let mut cmd = Command::new("kdialog");
        match mode {
            "folder" => {
                cmd.arg("--getexistingdirectory");
            }
            "image" => {
                cmd.args([
                    "--getopenfilename",
                    "",
                    "Images (*.jpg *.jpeg *.png *.webp)",
                ]);
            }
            _ => {
                cmd.args(["--getopenfilename", "", "Supported files (*.cbz *.zip *.epub *.txt *.md *.html *.xhtml *.jpg *.jpeg *.png *.webp *.toml)"]);
            }
        }
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .context("running kdialog")?
    } else {
        anyhow::bail!(
            "no native file dialog found (install zenity/kdialog, or type the path manually)"
        );
    };
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

/// Reveal a folder in the OS file manager (Explorer / Finder / xdg-open).
fn open_folder(path: &Path) -> Result<()> {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("explorer");
        c.arg(path);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(path);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("opening {}", path.display()))?;
    Ok(())
}

fn spawn_job(
    state: &State,
    kind: &str,
    args: &[String],
    label: String,
    output: Option<PathBuf>,
) -> Result<String> {
    let exe = std::env::current_exe().context("current executable")?;
    let n = state.seq.fetch_add(1, Ordering::SeqCst) + 1;
    let id = format!("{}-{}", chrono::Local::now().format("%H%M%S"), n);
    let jobs_dir = Config::home_path("jobs");
    std::fs::create_dir_all(&jobs_dir)?;
    let log_path = jobs_dir.join(format!("{id}.log"));
    let log_file = std::fs::File::create(&log_path)?;
    let stderr_file = log_file.try_clone()?;
    let child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .map_err(|e| anyhow!("could not start job: {e}"))?;
    state.jobs.lock().unwrap().insert(
        id.clone(),
        Job {
            kind: kind.to_string(),
            status: "running".into(),
            log_path,
            child: Some(child),
            started: now_time(),
            finished: None,
            label,
            output,
        },
    );
    Ok(id)
}

fn has_bubbles_array(p: &Path) -> bool {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("bubbles").and_then(|b| b.as_array()).map(|_| ()))
        .is_some()
}

/// Resolve an editor target to (allowed directory, sorted annotation files).
fn collect_editor_files(path: &Path) -> std::result::Result<(PathBuf, Vec<PathBuf>), String> {
    if path.is_file() {
        if path.extension().and_then(|e| e.to_str()) == Some("json") && has_bubbles_array(path) {
            let dir = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            return Ok((dir, vec![path.to_path_buf()]));
        }
        return Err(format!("not an annotation JSON file: {}", path.display()));
    }
    if !path.is_dir() {
        return Err(format!("path not found: {}", path.display()));
    }
    let candidates = [
        path.join("_cache").join("annotations"),
        path.join("annotations"),
        path.to_path_buf(),
    ];
    for dir in candidates {
        if !dir.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension().and_then(|e| e.to_str()) == Some("json")
                            && has_bubbles_array(p)
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        if !files.is_empty() {
            return Ok((dir, files));
        }
    }
    Err(format!(
        "no annotation cache found under {} (expected _cache/annotations/*.json)",
        path.display()
    ))
}

fn annotation_kind(v: Option<&str>) -> &'static str {
    match v.unwrap_or("").trim().to_lowercase().as_str() {
        "narration" => "narration",
        "thought" => "thought",
        "system" => "system",
        "sfx" => "sfx",
        "shout" => "shout",
        _ => "speech",
    }
}

fn handle(state: Arc<State>, mut request: tiny_http::Request) {
    let method = request.method().as_str().to_uppercase();
    let url = request.url().to_string();
    let path = url.split('?').next().unwrap_or("/").to_string();
    let query = parse_query(url.split_once('?').map(|(_, q)| q).unwrap_or(""));

    if method == "GET" && (path == "/" || path == "/index.html") {
        respond_text(
            request,
            200,
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html"),
        );
        return;
    }
    if method == "GET" && path == "/fonts/vazir.ttf" {
        respond_text(request, 200, "font/ttf", FONT_VAZIR_REGULAR);
        return;
    }
    if method == "GET" && path == "/fonts/lalezar.ttf" {
        respond_text(request, 200, "font/ttf", FONT_LALEZAR);
        return;
    }
    let cfg = match Config::load(state.cfg_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
            return;
        }
    };
    let lang = lang_of(&cfg, state.lang_override.as_deref());

    if method == "GET" && path == "/api/status" {
        let hist = pipeline::load_history();
        let pages: usize = hist.iter().map(|r| r.pages).sum();
        let bubbles: usize = hist.iter().map(|r| r.bubbles).sum();
        let nh = novel::load_novel_history();
        let novel_pages: usize = nh.iter().map(|r| r.pages).sum();
        respond_json(
            request,
            200,
            &json!({
                "ok": true, "version": env!("CARGO_PKG_VERSION"),
                "platform": std::env::consts::OS,
                "language": cfg.language, "target_language": cfg.target_language,
                "base_url": cfg.ai.base_url, "model": cfg.ai.model, "vision_model": cfg.ai.vision_model,
                "has_key": !cfg.ai.api_key.trim().is_empty(),
                "config_path": Config::resolve_path(state.cfg_path.as_deref()).display().to_string(),
                "workspace": cfg.dream.workspace, "public_config": cfg.public_json(),
                "history": { "runs": hist.len(), "pages": pages, "bubbles": bubbles,
                             "novel_runs": nh.len(), "novel_pages": novel_pages }
            }),
        );
        return;
    }
    if method == "POST" && path == "/api/config" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        // start from what is on disk (without env overrides) so env-only keys are not persisted
        let mut cfg2 = match Config::load_disk(state.cfg_path.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
                return;
            }
        };
        match apply_config_patch(&mut cfg2, &v).and_then(|_| cfg2.save(state.cfg_path.as_deref())) {
            Ok(path) => respond_json(
                request,
                200,
                &json!({"ok": true, "path": path.display().to_string(), "config": cfg2.public_json()}),
            ),
            Err(e) => respond_json(request, 400, &json!({"ok": false, "error": e.to_string()})),
        }
        return;
    }
    if method == "POST" && path == "/api/glossary" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let terms = v
            .get("terms")
            .and_then(|t| t.as_object())
            .cloned()
            .unwrap_or_default();
        let mut cfg2 = match Config::load_disk(state.cfg_path.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
                return;
            }
        };
        cfg2.style.glossary.clear();
        for (k, val) in terms {
            let k = k.trim().to_string();
            let dst = val.as_str().unwrap_or("").trim().to_string();
            if !k.is_empty() && !dst.is_empty() {
                cfg2.style.glossary.insert(k, dst);
            }
        }
        match cfg2.save(state.cfg_path.as_deref()) {
            Ok(_) => respond_json(
                request,
                200,
                &json!({"ok": true, "count": cfg2.style.glossary.len()}),
            ),
            Err(e) => respond_json(request, 500, &json!({"ok": false, "error": e.to_string()})),
        }
        return;
    }
    if method == "GET" && path == "/api/stats" {
        let hist = pipeline::load_history();
        let pages: usize = hist.iter().map(|r| r.pages).sum();
        let bubbles: usize = hist.iter().map(|r| r.bubbles).sum();
        let translated: usize = hist.iter().map(|r| r.translated).sum();
        let tm_hits: usize = hist.iter().map(|r| r.tm_hits).sum();
        let shortened: usize = hist.iter().map(|r| r.shortened).sum();
        let seconds: f64 = hist.iter().map(|r| r.duration_secs).sum();
        let nh = novel::load_novel_history();
        respond_json(
            request,
            200,
            &json!({"ok": true, "runs": hist.len(), "pages": pages, "bubbles": bubbles,
                "translated": translated, "tm_hits": tm_hits, "shortened": shortened,
                "total_seconds": seconds, "history": hist,
                "novel": {"runs": nh.len(), "chapters": nh.iter().map(|r| r.chapters).sum::<usize>(),
                    "paragraphs": nh.iter().map(|r| r.paragraphs).sum::<usize>(),
                    "pages": nh.iter().map(|r| r.pages).sum::<usize>(), "history": nh}}),
        );
        return;
    }
    if method == "GET" && path == "/api/report" {
        match latest_report() {
            Some((p, txt)) => respond_json(
                request,
                200,
                &json!({"ok": true, "path": p.display().to_string(), "report": txt}),
            ),
            None => respond_json(
                request,
                200,
                &json!({"ok": false, "error": tr(lang, "report.none")}),
            ),
        }
        return;
    }
    if method == "GET" && path == "/api/ideas" {
        let ideas = mine_ideas(&cfg, None);
        respond_json(request, 200, &json!({"ok": true, "ideas": ideas}));
        return;
    }
    if method == "POST" && path == "/api/pin" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let text = v
            .get("text")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if text.is_empty() {
            respond_json(request, 400, &json!({"ok": false, "error": "empty"}));
            return;
        }
        let q = Config::home_path("queue.md");
        if let Some(p) = q.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        use std::io::Write;
        let ok = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&q)
            .and_then(|mut f| writeln!(f, "- {text}"))
            .is_ok();
        respond_json(request, 200, &json!({"ok": ok}));
        return;
    }
    if method == "POST" && path == "/api/ask" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let prompt = v
            .get("prompt")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if prompt.is_empty() {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": tr(lang, "ask.empty")}),
            );
            return;
        }
        let client = match AiClient::from_config(&cfg, false) {
            Ok(c) => c,
            Err(e) => {
                respond_json(request, 200, &json!({"ok": false, "error": e.to_string()}));
                return;
            }
        };
        let lang_name = if lang.is_fa() { "Persian" } else { "English" };
        let system = format!("You are KUMO Assistant, the helpful AI companion inside the KUMO manga/manhwa translation studio. Answer clearly and practically in {lang_name}. Help with configuration, translation quality, Persian typography, debugging, and development ideas.");
        let reply = client.chat(&[msg_system(&system), msg_user(&prompt)]);
        match reply {
            Ok(reply) => respond_json(request, 200, &json!({"ok": true, "reply": reply})),
            Err(e) => respond_json(request, 200, &json!({"ok": false, "error": e.to_string()})),
        }
        return;
    }
    if method == "POST" && path == "/api/doctor" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let ai = v.get("ai").and_then(|b| b.as_bool()).unwrap_or(false);
        let report = collect_report(&cfg, lang, state.cfg_path.as_deref());
        let mut ai_reply: Option<String> = None;
        let mut ai_err: Option<String> = None;
        if ai {
            if cfg.ai.api_key.trim().is_empty() {
                ai_err = Some(tr(lang, "doctor.no_key").to_string());
            } else if let Ok(client) = AiClient::from_config(&cfg, false) {
                let lang_name = if lang.is_fa() { "Persian" } else { "English" };
                let system = format!("You are KUMO's AI debugging companion. Analyze this diagnostics report and give concise practical next steps in {lang_name}. Never invent secrets or API keys.");
                match client.chat(&[msg_system(&system), msg_user(&report)]) {
                    Ok(r) => ai_reply = Some(r),
                    Err(e) => ai_err = Some(e.to_string()),
                }
            }
        }
        respond_json(
            request,
            200,
            &json!({"ok": true, "report": report, "ai": ai_reply, "ai_error": ai_err}),
        );
        return;
    }
    if method == "POST" && path == "/api/jobs" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let kind = v
            .get("kind")
            .and_then(|k| k.as_str())
            .unwrap_or("")
            .to_string();
        let mut args: Vec<String> = Vec::new();
        if let Some(cfg_p) = &state.cfg_path {
            args.push("--config".into());
            args.push(cfg_p.clone());
        }
        args.push("--lang".into());
        args.push(lang.code().into());
        let (label, output): (String, Option<PathBuf>) = if kind == "translate" {
            let input = v
                .get("input")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if input.is_empty() {
                respond_json(
                    request,
                    400,
                    &json!({"ok": false, "error": "input path is required"}),
                );
                return;
            }
            args.push("translate".into());
            args.push(input.clone());
            let out_str = v
                .get("output")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let out_path = match &out_str {
                Some(o) => {
                    args.push("--output".into());
                    args.push(o.clone());
                    PathBuf::from(o)
                }
                None => pipeline::default_output(Path::new(&input)),
            };
            if v.get("mock").and_then(|b| b.as_bool()).unwrap_or(false) {
                args.push("--mock".into());
            }
            if v.get("force").and_then(|b| b.as_bool()).unwrap_or(false) {
                args.push("--force".into());
            }
            if v.get("no_end_page")
                .and_then(|b| b.as_bool())
                .unwrap_or(false)
            {
                args.push("--no-end-page".into());
            }
            if let Some(g) = v
                .get("glossary")
                .and_then(|s| s.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                args.push("--glossary".into());
                args.push(g.to_string());
            }
            if let Some(f) = v
                .get("formats")
                .and_then(|s| s.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                args.push("--formats".into());
                args.push(f.to_string());
            }
            (format!("translate: {input}"), Some(out_path))
        } else if kind == "novel" {
            let input = v
                .get("input")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if input.is_empty() {
                respond_json(
                    request,
                    400,
                    &json!({"ok": false, "error": "input path is required"}),
                );
                return;
            }
            args.push("novel".into());
            args.push(input.clone());
            let out_str = v
                .get("output")
                .and_then(|s| s.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let out_path = match &out_str {
                Some(o) => {
                    args.push("--output".into());
                    args.push(o.clone());
                    PathBuf::from(o)
                }
                None => novel::default_novel_output(Path::new(&input)),
            };
            if v.get("mock").and_then(|b| b.as_bool()).unwrap_or(false) {
                args.push("--mock".into());
            }
            if v.get("force").and_then(|b| b.as_bool()).unwrap_or(false) {
                args.push("--force".into());
            }
            for (key, flag) in [
                ("formats", "--formats"),
                ("title", "--title"),
                ("author", "--author"),
                ("tone", "--tone"),
                ("glossary", "--glossary"),
                ("series", "--series"),
            ] {
                if let Some(val) = v
                    .get(key)
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                {
                    args.push(flag.into());
                    args.push(val.to_string());
                }
            }
            (format!("novel: {input}"), Some(out_path))
        } else if kind == "demo" {
            args.push("demo".into());
            let out = Config::home_path("demo");
            args.push("--output".into());
            args.push(out.display().to_string());
            ("demo".to_string(), Some(out))
        } else if kind == "dream" {
            args.push("dream".into());
            if v.get("dry_run").and_then(|b| b.as_bool()).unwrap_or(false) {
                args.push("--dry-run".into());
            }
            if let Some(n) = v.get("max_tasks").and_then(|x| x.as_u64()) {
                args.push("--max-tasks".into());
                args.push(n.clamp(1, 12).to_string());
            }
            ("dream".to_string(), None)
        } else {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": "unknown job kind"}),
            );
            return;
        };
        match spawn_job(&state, &kind, &args, label.clone(), output) {
            Ok(id) => respond_json(request, 200, &json!({"ok": true, "id": id, "label": label})),
            Err(e) => respond_json(request, 500, &json!({"ok": false, "error": e.to_string()})),
        }
        return;
    }
    if method == "POST" && path == "/api/jobs/cancel" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let id = v.get("id").and_then(|s| s.as_str()).unwrap_or("");
        let mut map = state.jobs.lock().unwrap();
        let ok = if let Some(job) = map.get_mut(id) {
            if job.status == "running" {
                if let Some(mut child) = job.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                job.status = "cancelled".into();
                job.finished = Some(now_time());
            }
            true
        } else {
            false
        };
        drop(map);
        respond_json(
            request,
            200,
            &json!({"ok": ok, "error": if ok { Value::Null } else { Value::String("job not found".into()) }}),
        );
        return;
    }
    if method == "GET" && path == "/api/jobs" {
        let want_id = query.get("id").cloned();
        let mut map = state.jobs.lock().unwrap();
        refresh_jobs(&mut map);
        let out = if let Some(id) = want_id {
            match map.get(&id) {
                Some(job) => json!({"ok": true, "job": job_json(&id, job, true)}),
                None => json!({"ok": false, "error": "job not found"}),
            }
        } else {
            let mut list: Vec<Value> = map.iter().map(|(id, j)| job_json(id, j, false)).collect();
            list.sort_by(|a, b| {
                let sa = a["id"].as_str().unwrap_or("");
                let sb = b["id"].as_str().unwrap_or("");
                sb.cmp(sa)
            });
            json!({"ok": true, "jobs": list})
        };
        drop(map);
        respond_json(request, 200, &out);
        return;
    }
    if method == "GET" && path == "/api/job/files" {
        let id = query.get("id").cloned().unwrap_or_default();
        let output = {
            let mut map = state.jobs.lock().unwrap();
            refresh_jobs(&mut map);
            map.get(&id).and_then(|j| j.output.clone())
        };
        let Some(out_dir) = output else {
            respond_json(
                request,
                200,
                &json!({"ok": false, "error": "no output folder for this job"}),
            );
            return;
        };
        if !out_dir.is_dir() {
            respond_json(
                request,
                200,
                &json!({"ok": false, "error": format!("output folder not ready yet: {}", out_dir.display())}),
            );
            return;
        }
        let mut files: Vec<Value> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&out_dir) {
            let mut names: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect();
            names.sort();
            for p in names {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let ext = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|s| s.to_lowercase())
                    .unwrap_or_default();
                if matches!(
                    ext.as_str(),
                    "pdf"
                        | "cbz"
                        | "json"
                        | "epub"
                        | "md"
                        | "markdown"
                        | "txt"
                        | "jpg"
                        | "jpeg"
                        | "png"
                        | "webp"
                ) && !name.starts_with('.')
                {
                    files.push(json!({"name": name, "size": safe_dir_size(&p), "ext": ext}));
                }
            }
        }
        let mut pages: Vec<Value> = Vec::new();
        let pages_dir = out_dir.join("pages");
        if let Ok(rd) = std::fs::read_dir(&pages_dir) {
            let mut names: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect();
            names.sort();
            for p in names {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let ext = p
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|s| s.to_lowercase())
                    .unwrap_or_default();
                if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") && !name.starts_with('.')
                {
                    pages.push(json!({"name": name, "size": safe_dir_size(&p)}));
                }
            }
        }
        respond_json(
            request,
            200,
            &json!({"ok": true, "output": out_dir.display().to_string(), "files": files, "pages": pages}),
        );
        return;
    }
    if method == "GET" && path == "/api/job/file" {
        let id = query.get("id").cloned().unwrap_or_default();
        let name = query.get("name").cloned().unwrap_or_default();
        let download = query
            .get("download")
            .map(|v| v == "1" || v == "true")
            .unwrap_or(false);
        let output = {
            let map = state.jobs.lock().unwrap();
            map.get(&id).and_then(|j| j.output.clone())
        };
        let Some(out_dir) = output else {
            respond_json(request, 404, &json!({"ok": false, "error": "unknown job"}));
            return;
        };
        // strict allow-list: root PDF/CBZ/JSON files or `pages/<image>`; never any other path
        let (sub, base) = if let Some(rest) = name.strip_prefix("pages/") {
            ("pages", rest)
        } else {
            ("", name.as_str())
        };
        if base.is_empty()
            || base.contains('/')
            || base.contains('\\')
            || base.contains("..")
            || base.starts_with('.')
        {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": "invalid file name"}),
            );
            return;
        }
        let ext = Path::new(base)
            .extension()
            .and_then(|x| x.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        let allowed = if sub == "pages" {
            matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp")
        } else {
            matches!(
                ext.as_str(),
                "pdf"
                    | "cbz"
                    | "json"
                    | "epub"
                    | "md"
                    | "markdown"
                    | "txt"
                    | "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
            )
        };
        if !allowed {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": "file type not allowed"}),
            );
            return;
        }
        let full = if sub == "pages" {
            out_dir.join("pages").join(base)
        } else {
            out_dir.join(base)
        };
        let canon_out = out_dir.canonicalize().unwrap_or_else(|_| out_dir.clone());
        let canon_full = full.canonicalize().unwrap_or_else(|_| full.clone());
        if !canon_full.starts_with(&canon_out) || !full.is_file() {
            respond_json(
                request,
                404,
                &json!({"ok": false, "error": "file not found"}),
            );
            return;
        }
        let bytes = match std::fs::read(&full) {
            Ok(b) => b,
            Err(e) => {
                respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
                return;
            }
        };
        let mut resp = tiny_http::Response::from_data(bytes)
            .with_status_code(200)
            .with_header(header("Content-Type", content_type_for(base)))
            .with_header(header("Cache-Control", "private, max-age=3600"));
        if download {
            let ascii: String = base
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if let Ok(h) = tiny_http::Header::from_bytes(
                b"Content-Disposition".as_ref(),
                format!("attachment; filename=\"{ascii}\"").as_bytes(),
            ) {
                resp = resp.with_header(h);
            }
        }
        let _ = request.respond(resp);
        return;
    }
    if method == "POST" && path == "/api/editor/load" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let raw_path = v.get("path").and_then(|s| s.as_str()).unwrap_or("").trim();
        if raw_path.is_empty() {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": "path is required"}),
            );
            return;
        }
        let target = PathBuf::from(raw_path);
        match collect_editor_files(&target) {
            Ok((dir, files)) => {
                let mut out_files: Vec<Value> = Vec::new();
                let mut total = 0usize;
                for f in files.iter().take(80) {
                    let Ok(txt) = std::fs::read_to_string(f) else {
                        continue;
                    };
                    let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                        continue;
                    };
                    let Some(arr) = val.get("bubbles").and_then(|b| b.as_array()) else {
                        continue;
                    };
                    let mut bubbles: Vec<Value> = Vec::new();
                    for (i, item) in arr.iter().enumerate() {
                        let source = item.get("text").and_then(|x| x.as_str()).unwrap_or("");
                        let translation = item
                            .get("translated")
                            .and_then(|x| x.as_str())
                            .unwrap_or("");
                        let kind = annotation_kind(item.get("type").and_then(|x| x.as_str()));
                        bubbles.push(json!({
                            "i": i, "type": kind, "source": source, "translation": translation
                        }));
                        total += 1;
                    }
                    let name = f
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    out_files.push(json!({"file": name, "bubbles": bubbles}));
                }
                respond_json(
                    request,
                    200,
                    &json!({
                        "ok": true,
                        "path": dir.display().to_string(),
                        "target_language": cfg.target_language,
                        "total": total,
                        "files": out_files
                    }),
                );
            }
            Err(e) => respond_json(request, 200, &json!({"ok": false, "error": e})),
        }
        return;
    }
    if method == "POST" && path == "/api/editor/save" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let raw_path = v.get("path").and_then(|s| s.as_str()).unwrap_or("").trim();
        if raw_path.is_empty() {
            respond_json(
                request,
                400,
                &json!({"ok": false, "error": "path is required"}),
            );
            return;
        }
        let edits = v
            .get("edits")
            .and_then(|e| e.as_array())
            .cloned()
            .unwrap_or_default();
        let target = PathBuf::from(raw_path);
        let (_dir, files) = match collect_editor_files(&target) {
            Ok(x) => x,
            Err(e) => {
                respond_json(request, 200, &json!({"ok": false, "error": e}));
                return;
            }
        };
        // group edits by file
        let mut grouped: std::collections::BTreeMap<String, Vec<(usize, String, String)>> =
            std::collections::BTreeMap::new();
        for e in &edits {
            let file = e.get("file").and_then(|x| x.as_str()).unwrap_or("");
            let idx = e.get("i").and_then(|x| x.as_u64()).unwrap_or(u64::MAX) as usize;
            let source = e
                .get("source")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let tr = e
                .get("translation")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            if file.contains('/') || file.contains('\\') || file.contains("..") || file.is_empty() {
                continue;
            }
            grouped
                .entry(file.to_string())
                .or_default()
                .push((idx, source, tr));
        }
        let mut tm = TranslationMemory::open_default();
        let mut updated = 0usize;
        let mut skipped = 0usize;
        let mut touched: Vec<String> = Vec::new();
        for (fname, list) in grouped {
            let Some(fp) = files
                .iter()
                .find(|f| f.file_name().and_then(|n| n.to_str()) == Some(fname.as_str()))
            else {
                skipped += list.len();
                continue;
            };
            let Ok(txt) = std::fs::read_to_string(fp) else {
                skipped += list.len();
                continue;
            };
            let Ok(mut val) = serde_json::from_str::<Value>(&txt) else {
                skipped += list.len();
                continue;
            };
            let Some(arr) = val.get_mut("bubbles").and_then(|b| b.as_array_mut()) else {
                skipped += list.len();
                continue;
            };
            let mut file_changed = false;
            for (idx, source, tr) in list {
                let Some(item) = arr.get_mut(idx) else {
                    skipped += 1;
                    continue;
                };
                let current_src = item
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if current_src != source.trim() {
                    skipped += 1; // file changed underneath; never overwrite the wrong line
                    continue;
                }
                let kind = annotation_kind(item.get("type").and_then(|x| x.as_str()));
                let tr_trim = tr.trim().to_string();
                if let Some(obj) = item.as_object_mut() {
                    if tr_trim.is_empty() {
                        obj.remove("translated");
                    } else {
                        obj.insert("translated".into(), Value::String(tr_trim.clone()));
                    }
                }
                if !tr_trim.is_empty() && !current_src.eq_ignore_ascii_case(&tr_trim) {
                    tm.insert(
                        &current_src,
                        &tr_trim,
                        kind,
                        &cfg.target_language,
                        "dashboard",
                    );
                }
                updated += 1;
                file_changed = true;
            }
            if file_changed {
                let pretty = match serde_json::to_string_pretty(&val) {
                    Ok(p) => p,
                    Err(e) => {
                        respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
                        return;
                    }
                };
                if let Err(e) = write_atomic_str(fp, &pretty) {
                    respond_json(
                        request,
                        500,
                        &json!({"ok": false, "error": format!("saving {}: {e}", fp.display())}),
                    );
                    return;
                }
                touched.push(fname);
            }
        }
        let tm_entries = tm.len();
        if let Err(e) = tm.save() {
            respond_json(
                request,
                200,
                &json!({"ok": false, "error": format!("saving translation memory: {e}")}),
            );
            return;
        }
        respond_json(
            request,
            200,
            &json!({"ok": true, "updated": updated, "skipped": skipped, "files": touched, "tm_entries": tm_entries}),
        );
        return;
    }
    if method == "POST" && path == "/api/jobs/open" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let id = v.get("id").and_then(|s| s.as_str()).unwrap_or("");
        let output = {
            let map = state.jobs.lock().unwrap();
            map.get(id).and_then(|j| j.output.clone())
        };
        match output {
            Some(p) if p.is_dir() => match open_folder(&p) {
                Ok(()) => respond_json(
                    request,
                    200,
                    &json!({"ok": true, "path": p.display().to_string()}),
                ),
                Err(e) => respond_json(request, 200, &json!({"ok": false, "error": e.to_string()})),
            },
            Some(p) => respond_json(
                request,
                200,
                &json!({"ok": false, "error": format!("output folder is not ready yet: {}", p.display())}),
            ),
            None => respond_json(
                request,
                200,
                &json!({"ok": false, "error": "job not found or has no output folder"}),
            ),
        }
        return;
    }
    if method == "POST" && path == "/api/pick" {
        let body = read_body(&mut request);
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let mode = v.get("mode").and_then(|s| s.as_str()).unwrap_or("file");
        match pick_native_path(mode) {
            Ok(Some(p)) => respond_json(request, 200, &json!({"ok": true, "path": p})),
            Ok(None) => respond_json(request, 200, &json!({"ok": false, "cancelled": true})),
            Err(e) => respond_json(request, 200, &json!({"ok": false, "error": e.to_string()})),
        }
        return;
    }
    respond_json(request, 404, &json!({"ok": false, "error": "not found"}));
}

/// On Windows, prefer a clean chromeless app window through Edge or Chrome (`--app=`) so the
/// dashboard feels like a native desktop studio; falls back to the default browser otherwise.
#[cfg(target_os = "windows")]
fn try_open_studio_window(url: &str) -> bool {
    if std::env::var("KUMO_BROWSER")
        .map(|v| v.eq_ignore_ascii_case("default"))
        .unwrap_or(false)
    {
        return false;
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Ok(base) = std::env::var(var) {
            let b = PathBuf::from(base);
            candidates.push(
                b.join("Microsoft")
                    .join("Edge")
                    .join("Application")
                    .join("msedge.exe"),
            );
            candidates.push(
                b.join("Google")
                    .join("Chrome")
                    .join("Application")
                    .join("chrome.exe"),
            );
        }
    }
    for exe in candidates {
        if !exe.is_file() {
            continue;
        }
        let spawned = Command::new(&exe)
            .arg(format!("--app={url}"))
            .arg("--window-size=1440,940")
            .arg("--no-first-run")
            .arg("--disable-features=Translate")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if spawned.is_ok() {
            return true;
        }
    }
    false
}

#[cfg(not(target_os = "windows"))]
fn try_open_studio_window(_url: &str) -> bool {
    false
}

/// Open `url` in a clean studio window (Windows Edge/Chrome app mode when available) or the
/// default browser without blocking KUMO (best effort, all platforms).
pub fn open_in_browser(url: &str) {
    if try_open_studio_window(url) {
        return;
    }
    let spawned = if cfg!(target_os = "windows") {
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    } else {
        Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    };
    if let Err(e) = spawned {
        eprintln!("[kumo] could not open a browser automatically ({e}); open {url} manually");
    }
}

pub fn run_ui(
    cfg_path: Option<String>,
    lang_override: Option<String>,
    port_override: Option<u16>,
    host: &str,
    open_browser: bool,
) -> Result<()> {
    let cfg = Config::load(cfg_path.as_deref())?;
    let lang = lang_of(&cfg, lang_override.as_deref());
    let port = port_override.unwrap_or(cfg.ui.port);
    let addr = format!("{host}:{port}");
    let server =
        tiny_http::Server::http(addr.as_str()).map_err(|e| anyhow!("cannot bind {addr}: {e}"))?;
    let url = format!("http://{addr}/");
    println!("☁️  {} {url}", tr(lang, "ui.starting"));
    println!("   {}", tr(lang, "ui.stop"));
    if open_browser {
        open_in_browser(&url);
    }
    let state = Arc::new(State {
        cfg_path,
        lang_override,
        jobs: Mutex::new(HashMap::new()),
        seq: AtomicU64::new(0),
    });
    for request in server.incoming_requests() {
        let st = Arc::clone(&state);
        std::thread::spawn(move || handle(st, request));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_and_patch_validation() {
        let q = parse_query("id=abc%2F1&name=pages%2F001_x.jpg&download=1");
        assert_eq!(q["id"], "abc/1");
        assert_eq!(q["name"], "pages/001_x.jpg");
        assert_eq!(url_decode("a+b%20c"), "a b c");
        let mut cfg = Config::default();
        cfg.ai.api_key = "real-secret".into();
        let patch = json!({
            "ai": {"model": "new-model", "api_key": "••••••••", "max_tokens": 100000},
            "render": {"quality": 500},
            "style": {"review": true},
            "dream": {"max_tasks": 99}
        });
        apply_config_patch(&mut cfg, &patch).unwrap();
        assert_eq!(cfg.ai.model, "new-model");
        assert_eq!(
            cfg.ai.api_key, "real-secret",
            "masked key must never overwrite"
        );
        assert_eq!(cfg.ai.max_tokens, 65_536);
        assert_eq!(cfg.render.quality, 100);
        assert!(cfg.style.review);
        assert_eq!(cfg.dream.max_tasks, 12);
        // a real new key is accepted
        apply_config_patch(&mut cfg, &json!({"ai": {"api_key": "new-secret"}})).unwrap();
        assert_eq!(cfg.ai.api_key, "new-secret");
        // empty base_url is rejected
        assert!(apply_config_patch(&mut cfg, &json!({"ai": {"base_url": ""}})).is_err());
    }
}
