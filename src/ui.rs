//! Local bilingual web dashboard (tiny_http, zero external web assets).

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::ai::{msg_system, msg_user, AiClient};
use crate::config::Config;
use crate::doctor::collect_report;
use crate::dream::{latest_report, mine_ideas};
use crate::i18n::{tr, Lang};
use crate::text::FONT_VAZIR_REGULAR;

struct Job {
    kind: String,
    status: String,
    log_path: std::path::PathBuf,
    child: Option<Child>,
    started: String,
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
        .with_header(header("Content-Type", content_type));
    let _ = req.respond(resp);
}

fn read_body(req: &mut tiny_http::Request) -> String {
    let mut s = String::new();
    let _ = req.as_reader().read_to_string(&mut s);
    s
}

fn tail_file(path: &std::path::Path, max_bytes: usize) -> String {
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

pub fn run_ui(
    cfg_path: Option<String>,
    lang_override: Option<String>,
    port_override: Option<u16>,
    host: &str,
) -> Result<()> {
    let cfg = Config::load(cfg_path.as_deref())?;
    let lang = lang_of(&cfg, lang_override.as_deref());
    let port = port_override.unwrap_or(cfg.ui.port);
    let addr = format!("{host}:{port}");
    let server =
        tiny_http::Server::http(addr.as_str()).map_err(|e| anyhow!("cannot bind {addr}: {e}"))?;
    println!("☁️  {} http://{addr}/", tr(lang, "ui.starting"));
    println!("   {}", tr(lang, "ui.stop"));
    let jobs: Arc<Mutex<HashMap<String, Job>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut job_seq: u64 = 0;

    for mut request in server.incoming_requests() {
        let method = request.method().as_str().to_uppercase();
        let url = request.url().to_string();
        let path = url.split('?').next().unwrap_or("/").to_string();
        let query = url
            .split_once('?')
            .map(|(_, q)| q.to_string())
            .unwrap_or_default();

        if method == "GET" && (path == "/" || path == "/index.html") {
            respond_text(
                request,
                200,
                "text/html; charset=utf-8",
                include_bytes!("../web/index.html"),
            );
            continue;
        }
        if method == "GET" && path == "/fonts/vazir.ttf" {
            respond_text(request, 200, "font/ttf", FONT_VAZIR_REGULAR);
            continue;
        }
        let cfg = match Config::load(cfg_path.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                respond_json(request, 500, &json!({"ok": false, "error": e.to_string()}));
                continue;
            }
        };
        let lang = lang_of(&cfg, lang_override.as_deref());

        if method == "GET" && path == "/api/status" {
            respond_json(
                request,
                200,
                &json!({
                    "ok": true, "version": env!("CARGO_PKG_VERSION"),
                    "language": cfg.language, "target_language": cfg.target_language,
                    "base_url": cfg.ai.base_url, "model": cfg.ai.model, "vision_model": cfg.ai.vision_model,
                    "has_key": !cfg.ai.api_key.trim().is_empty(), "config_path": Config::resolve_path(cfg_path.as_deref()).display().to_string(),
                    "workspace": cfg.dream.workspace, "public_config": cfg.public_json()
                }),
            );
            continue;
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
            continue;
        }
        if method == "GET" && path == "/api/ideas" {
            let ideas = mine_ideas(&cfg, None);
            respond_json(request, 200, &json!({"ok": true, "ideas": ideas}));
            continue;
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
                continue;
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
            continue;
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
                continue;
            }
            let client = match AiClient::from_config(&cfg, false) {
                Ok(c) => c,
                Err(e) => {
                    respond_json(request, 200, &json!({"ok": false, "error": e.to_string()}));
                    continue;
                }
            };
            let lang_name = if lang.is_fa() { "Persian" } else { "English" };
            let system = format!("You are KUMO Assistant, the helpful AI companion inside the KUMO manga/manhwa translation studio. Answer clearly and practically in {lang_name}. Help with configuration, translation quality, debugging, and development ideas.");
            match client.chat(&[msg_system(&system), msg_user(&prompt)]) {
                Ok(reply) => respond_json(request, 200, &json!({"ok": true, "reply": reply})),
                Err(e) => respond_json(request, 200, &json!({"ok": false, "error": e.to_string()})),
            }
            continue;
        }
        if method == "POST" && path == "/api/doctor" {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or_default();
            let ai = v.get("ai").and_then(|b| b.as_bool()).unwrap_or(false);
            let report = collect_report(&cfg, lang, cfg_path.as_deref());
            let mut ai_reply: Option<String> = None;
            let mut ai_err: Option<String> = None;
            if ai {
                if cfg.ai.api_key.trim().is_empty() {
                    ai_err = Some(tr(lang, "doctor.no_key").to_string());
                } else if let Ok(client) = AiClient::from_config(&cfg, false) {
                    let lang_name = if lang.is_fa() { "Persian" } else { "English" };
                    let system = format!("You are KUMO's AI debugging companion. Analyze this diagnostics report and give concise practical next steps in {lang_name}. Never invent secrets.");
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
            continue;
        }
        if method == "POST" && path == "/api/jobs" {
            let body = read_body(&mut request);
            let v: Value = serde_json::from_str(&body).unwrap_or_default();
            let kind = v
                .get("kind")
                .and_then(|k| k.as_str())
                .unwrap_or("")
                .to_string();
            let exe = std::env::current_exe().context("current executable")?;
            let mut args: Vec<String> = vec!["--lang".into(), lang.code().into()];
            let label = if kind == "translate" {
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
                    continue;
                }
                args.push("translate".into());
                args.push(input.clone());
                if let Some(o) = v.get("output").and_then(|s| s.as_str()) {
                    if !o.trim().is_empty() {
                        args.push("--output".into());
                        args.push(o.trim().to_string());
                    }
                }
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
                if let Some(cfg_p) = &cfg_path {
                    /* global config must precede subcommand; rebuild */
                    args.insert(2, "--config".into());
                    args.insert(3, cfg_p.clone());
                }
                format!("translate: {input}")
            } else if kind == "dream" {
                args.push("dream".into());
                if v.get("dry_run").and_then(|b| b.as_bool()).unwrap_or(false) {
                    args.push("--dry-run".into());
                }
                if let Some(cfg_p) = &cfg_path {
                    args.insert(2, "--config".into());
                    args.insert(3, cfg_p.clone());
                }
                "dream".to_string()
            } else {
                respond_json(
                    request,
                    400,
                    &json!({"ok": false, "error": "unknown job kind"}),
                );
                continue;
            };
            job_seq += 1;
            let id = format!("{}-{}", chrono::Local::now().format("%H%M%S"), job_seq);
            let jobs_dir = Config::home_path("jobs");
            let _ = std::fs::create_dir_all(&jobs_dir);
            let log_path = jobs_dir.join(format!("{id}.log"));
            let log_file = std::fs::File::create(&log_path)?;
            let stderr_file = log_file.try_clone()?;
            match Command::new(exe)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file))
                .stderr(Stdio::from(stderr_file))
                .spawn()
            {
                Ok(child) => {
                    jobs.lock().unwrap().insert(
                        id.clone(),
                        Job {
                            kind: kind.clone(),
                            status: "running".into(),
                            log_path,
                            child: Some(child),
                            started: chrono::Local::now().format("%H:%M:%S").to_string(),
                        },
                    );
                    respond_json(request, 200, &json!({"ok": true, "id": id, "label": label}));
                }
                Err(e) => respond_json(request, 500, &json!({"ok": false, "error": e.to_string()})),
            }
            continue;
        }
        if method == "GET" && path == "/api/jobs" {
            let want_id = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("id="))
                .map(|s| s.to_string());
            let mut map = jobs.lock().unwrap();
            for job in map.values_mut() {
                if job.status == "running" {
                    if let Some(child) = job.child.as_mut() {
                        match child.try_wait() {
                            Ok(Some(st)) => {
                                job.status = if st.success() {
                                    "done".into()
                                } else {
                                    format!("failed ({st})")
                                };
                                job.child = None;
                            }
                            Ok(None) => {}
                            Err(_) => {
                                job.status = "unknown".into();
                            }
                        }
                    }
                }
            }
            if let Some(id) = want_id {
                if let Some(job) = map.get(&id) {
                    let log = tail_file(&job.log_path, 24_000);
                    respond_json(
                        request,
                        200,
                        &json!({"ok": true, "job": {"id": id, "kind": job.kind, "status": job.status, "started": job.started, "log": log}}),
                    );
                } else {
                    respond_json(
                        request,
                        200,
                        &json!({"ok": false, "error": "job not found"}),
                    );
                }
            } else {
                let list: Vec<Value> = map.iter().map(|(id, j)| json!({"id": id, "kind": j.kind, "status": j.status, "started": j.started})).collect();
                respond_json(request, 200, &json!({"ok": true, "jobs": list}));
            }
            continue;
        }
        respond_json(request, 404, &json!({"ok": false, "error": "not found"}));
    }
    Ok(())
}
