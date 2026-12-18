//! KUMO Dream — sleepytoken-inspired overnight idea worker.
//! Mines ideas from notes/TODO files + the pin queue, asks AI to turn the best ones into specs,
//! optionally runs an external coding agent in each task folder (with git checkpoints) and writes a morning report.

use anyhow::{bail, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::ai::{extract_json, msg_system, msg_user, AiClient};
use crate::config::{ensure_dir, Config};
use crate::i18n::{tr, Lang};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Idea {
    pub title: String,
    pub source: String,
    pub detail: String,
    pub score: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: usize,
    pub title: String,
    pub source: String,
    pub why: String,
    pub spec: String,
    pub plan: Vec<String>,
    pub prompt: String,
    pub status: String,
    pub folder: String,
}

fn add_idea(
    out: &mut Vec<Idea>,
    seen: &mut HashMap<String, usize>,
    title: &str,
    source: &str,
    detail: &str,
    base_score: u32,
) {
    let t = title
        .trim()
        .trim_start_matches(['-', '*', '•'])
        .trim()
        .to_string();
    if t.chars().count() < 4 || t.chars().count() > 200 {
        return;
    }
    let low = t.to_lowercase();
    if let Some(&idx) = seen.get(&low) {
        out[idx].score += base_score.max(1);
        return;
    }
    let mut score = base_score.max(1);
    let up = low.as_str();
    for kw in [
        "fix",
        "bug",
        "add",
        "build",
        "support",
        "feature",
        "improve",
        "refactor",
        "test",
        "docs",
        "ui",
        "api",
        "speed",
        "quality",
        "ترجمه",
        "بهبود",
        "افزودن",
        "رفع",
        "باگ",
    ] {
        if up.contains(kw) {
            score += 1;
        }
    }
    if up.contains("when ") || up.contains("maybe ") {
        score = score.saturating_sub(1);
    }
    seen.insert(low, out.len());
    out.push(Idea {
        title: t,
        source: source.to_string(),
        detail: detail.chars().take(600).collect(),
        score,
    });
}

fn scan_markdown_file(path: &Path, out: &mut Vec<Idea>, seen: &mut HashMap<String, usize>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let src = path.display().to_string();
    let mut in_ideas_section = false;
    let mut section_level = 0usize;
    for line in text.lines() {
        let trim = line.trim();
        if trim.starts_with('#') {
            let level = trim.chars().take_while(|c| *c == '#').count();
            let title = trim.trim_start_matches('#').trim().to_lowercase();
            let is_idea_head = [
                "idea",
                "ideas",
                "todo",
                "to do",
                "next",
                "next steps",
                "backlog",
                "roadmap",
                "ایده",
                "کارها",
                "بعدی",
            ]
            .iter()
            .any(|k| title.contains(k));
            if in_ideas_section && level <= section_level {
                in_ideas_section = false;
            }
            if is_idea_head {
                in_ideas_section = true;
                section_level = level;
            }
            continue;
        }
        let low = trim.to_lowercase();
        let candidate = if let Some(rest) = trim.strip_prefix("- [ ]") {
            Some(rest.trim().to_string())
        } else if let Some(rest) = trim.strip_prefix("* [ ]") {
            Some(rest.trim().to_string())
        } else if low.starts_with("todo:")
            || low.starts_with("idea:")
            || low.starts_with("next:")
            || low.starts_with("fixme:")
            || low.starts_with("note:")
        {
            Some(
                trim.split_once(':')
                    .map(|(_, r)| r.trim().to_string())
                    .unwrap_or_default(),
            )
        } else if in_ideas_section
            && (trim.starts_with("- ") || trim.starts_with("* ") || regex_numbered(trim))
        {
            Some(
                trim.trim_start_matches(['-', '*'])
                    .trim()
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')')
                    .trim()
                    .to_string(),
            )
        } else {
            None
        };
        if let Some(t) = candidate {
            if !t.is_empty() {
                let detail_line = format!("{}: {}", src, trim);
                add_idea(out, seen, &t, &src, &detail_line, 1);
            }
        }
    }
}

fn regex_numbered(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_digit() => {
            matches!(chars.next(), Some('.') | Some(')'))
        }
        _ => false,
    }
}

/// Mine ideas from the pin queue, workspace note files and configured sources.
/// Mine TODO/FIXME comments from source code under the workspace (bounded depth/size/count).
fn mine_code_todos(ws: &Path, out: &mut Vec<Idea>, seen: &mut HashMap<String, usize>) {
    const EXTS: &[&str] = &[
        "rs", "py", "ts", "tsx", "js", "jsx", "mjs", "go", "java", "kt", "kts", "c", "h", "cc",
        "cpp", "hpp", "cs", "rb", "php", "swift", "lua", "sh", "bash", "zsh", "sql", "vue",
        "svelte", "html", "css", "scss", "md",
    ];
    const SKIP_DIRS: &[&str] = &[
        "target",
        "node_modules",
        ".git",
        "dist",
        "build",
        "vendor",
        "__pycache__",
        ".venv",
        "venv",
        ".cache",
        ".next",
        ".nuxt",
        ".svelte-kit",
        "coverage",
        "tmp",
        "temp",
        ".idea",
        ".vscode",
        "out",
        "bin",
        "obj",
        "Pods",
        ".gradle",
        ".tox",
        ".mypy_cache",
        ".pytest_cache",
    ];
    let mut scanned = 0usize;
    let mut found = 0usize;
    for entry in walkdir::WalkDir::new(ws)
        .max_depth(4)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if found >= 50 || scanned >= 4000 {
            break;
        }
        let path = entry.path();
        if entry.file_type().is_dir() {
            continue;
        }
        // only check folders inside the workspace (an ancestor like /tmp or /home/user/tmp is fine)
        let rel_path = path.strip_prefix(ws).unwrap_or(path);
        if rel_path.components().any(|c| {
            SKIP_DIRS
                .iter()
                .any(|d| c.as_os_str().to_string_lossy() == *d)
        }) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        if !EXTS.contains(&ext.as_str()) {
            continue;
        }
        if entry.metadata().map(|m| m.len() > 220_000).unwrap_or(true) {
            continue;
        }
        scanned += 1;
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let rel = rel_path.display().to_string();
        for (ln, line) in text.lines().enumerate() {
            if found >= 50 {
                break;
            }
            let trimmed = line.trim();
            let marker_pos = ["TODO", "FIXME", "XXX", "HACK"]
                .iter()
                .find_map(|m| trimmed.find(m).map(|p| (m, p)));
            let Some((marker, pos)) = marker_pos else {
                continue;
            };
            // require a delimiter right after the marker ("TODO:", "TODO ", "FIXME(")
            // a marker directly inside quotes/escape is documentation or a string literal, not a task
            if trimmed[..pos]
                .chars()
                .next_back()
                .map(|c| matches!(c, '"' | '\'' | '`' | '\\'))
                .unwrap_or(false)
            {
                continue;
            }
            let rest = &trimmed[pos + marker.len()..];
            if !rest.is_empty() && !rest.starts_with([':', ' ', '(', '-']) {
                continue;
            }
            // "TODO / IDEAS / NOTES" style prose is documentation, not a task
            if rest.trim_start().starts_with('/') || rest.trim_start().starts_with(',') {
                continue;
            }
            let first_line = rest.split("\\n").next().unwrap_or(rest);
            let note: String = first_line
                .trim_start_matches([':', ' ', '-', '('])
                .trim_end_matches(['*', '/', '>', ')'])
                .trim()
                .chars()
                .take(150)
                .collect();
            if note.chars().count() < 4 {
                continue;
            }
            let title = format!("{marker}: {note}");
            let detail = format!(
                "{rel}:{} — {}",
                ln + 1,
                trimmed.chars().take(240).collect::<String>()
            );
            add_idea(out, seen, &title, &format!("{rel}:{}", ln + 1), &detail, 3);
            found += 1;
        }
    }
}

pub fn mine_ideas(cfg: &Config, workspace_override: Option<&str>) -> Vec<Idea> {
    let mut ideas: Vec<Idea> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    // 1) pin queue
    let queue = Config::home_path("queue.md");
    if let Ok(text) = std::fs::read_to_string(&queue) {
        for line in text.lines() {
            let t = line.trim().trim_start_matches(['-', '*']).trim();
            if !t.is_empty() {
                add_idea(&mut ideas, &mut seen, t, "queue.md", t, 4);
            }
        }
    }
    // 2) workspace files
    let ws = workspace_override
        .map(PathBuf::from)
        .or_else(|| {
            if cfg.dream.workspace.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(cfg.dream.workspace.trim()))
            }
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let named = [
        "TODO.md",
        "IDEAS.md",
        "NOTES.md",
        "ROADMAP.md",
        "BACKLOG.md",
        "PLAN.md",
        "todo.md",
        "ideas.md",
        "notes.md",
    ];
    let mut files: Vec<PathBuf> = Vec::new();
    let ideas_dir = ws.join("ideas");
    if ideas_dir.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&ideas_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    files.push(p);
                }
            }
        }
    }
    for n in named {
        let p = ws.join(n);
        if p.is_file() {
            files.push(p);
        }
    }
    for extra in &cfg.dream.sources {
        let p = PathBuf::from(extra);
        if p.is_file() {
            files.push(p);
        } else if p.is_dir() {
            for e in walkdir::WalkDir::new(&p).max_depth(3).into_iter().flatten() {
                let path = e.path();
                if path.is_file()
                    && matches!(path.file_name().and_then(|s| s.to_str()), Some(n) if named.contains(&n))
                {
                    files.push(path.to_path_buf());
                }
            }
        }
    }
    files.sort();
    files.dedup();
    for f in files {
        scan_markdown_file(&f, &mut ideas, &mut seen);
    }
    // 3) TODO / FIXME comments in source code
    mine_code_todos(&ws, &mut ideas, &mut seen);
    ideas.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    ideas.truncate(80);
    ideas
}

fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "task".into()
    } else {
        out.chars().take(42).collect()
    }
}

fn heuristic_task(id: usize, idea: &Idea) -> Task {
    let title = idea.title.clone();
    let spec = format!("# SPEC — {title}\n\n## Goal\n{title}\n\n## Source\n{}\n\n## Acceptance criteria\n- [ ] The idea is implemented cleanly with tests where practical.\n- [ ] `cargo test` / project test suite passes.\n- [ ] Documentation/README updated if user-facing behavior changed.\n", idea.detail);
    let plan = vec![
        "Inspect the repository and locate the relevant module(s).".into(),
        "Implement the smallest coherent change that fulfils the goal.".into(),
        "Add or update tests and run the project test suite.".into(),
        "Commit the work locally (never push).".into(),
    ];
    let prompt = format!("You are working inside this task folder. Read SPEC.md and NOTES.md.\nGoal: {title}\nSource idea: {}\nImplement it in a separate working copy or the task folder, run the tests, and write a summary into DONE.md. Never push, publish, send messages or access secrets. Work only inside this folder.", idea.detail);
    Task {
        id,
        title,
        source: idea.source.clone(),
        why: format!("Mined from {} (score {})", idea.source, idea.score),
        spec,
        plan,
        prompt,
        status: "planned".into(),
        folder: String::new(),
    }
}

fn ai_pick_tasks(
    cfg: &Config,
    ideas: &[Idea],
    max_tasks: usize,
    lang: Lang,
    log: &dyn Fn(&str),
) -> Result<Vec<Task>> {
    let client = AiClient::from_config(cfg, false)?;
    let list: Vec<serde_json::Value> = ideas.iter().take(40).enumerate().map(|(i, x)| serde_json::json!({"id": i, "title": x.title, "source": x.source, "detail": x.detail, "score": x.score})).collect();
    let lang_name = if lang.is_fa() { "Persian" } else { "English" };
    let system = format!("You are KUMO Dream's planner. From the user's unfinished ideas/notes, pick the best {max_tasks} tasks that are valuable, unfinished and doable alone in a few hours. For each, write a concrete spec, an ordered plan and a ready-to-run prompt for a coding agent. Work in {} for prose fields. Never instruct the agent to push, publish, spend money or read secrets. Return ONLY valid JSON: {{\"tasks\":[{{\"id\":0,\"title\":\"...\",\"why\":\"...\",\"spec\":\"...\",\"plan\":[\"...\"],\"prompt\":\"...\"}}]}}", lang_name);
    let msgs = vec![
        msg_system(&system),
        msg_user(&serde_json::to_string(&list)?),
    ];
    let content = client.chat(&msgs)?;
    let v = extract_json(&content)?;
    let arr = v
        .get("tasks")
        .and_then(|t| t.as_array())
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, item) in arr.iter().take(max_tasks).enumerate() {
        let id = item
            .get("id")
            .and_then(|x| x.as_u64())
            .map(|x| x as usize)
            .unwrap_or(0);
        let idea = ideas.get(id).cloned().unwrap_or_else(|| {
            ideas.get(i).cloned().unwrap_or(Idea {
                title: "Idea".into(),
                source: "notes".into(),
                detail: String::new(),
                score: 0,
            })
        });
        let title = item
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or(&idea.title)
            .trim()
            .to_string();
        let why = item
            .get("why")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let spec = item
            .get("spec")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let plan: Vec<String> = item
            .get("plan")
            .and_then(|x| x.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let prompt = item
            .get("prompt")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let base = heuristic_task(i, &idea);
        out.push(Task {
            id: i,
            title,
            source: idea.source.clone(),
            why: if why.is_empty() { base.why } else { why },
            spec: if spec.is_empty() { base.spec } else { spec },
            plan: if plan.is_empty() { base.plan } else { plan },
            prompt: if prompt.is_empty() {
                base.prompt
            } else {
                prompt
            },
            status: "planned".into(),
            folder: String::new(),
        });
        log(&format!("AI picked task {}", out.len()));
    }
    if out.is_empty() {
        bail!("AI returned no tasks");
    }
    Ok(out)
}

fn git_checkpoint(folder: &Path, msg: &str) {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(folder)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    };
    if !folder.join(".git").exists() {
        let _ = git(&["init", "-q"]);
        let _ = git(&["config", "user.email", "kumo@local"]);
        let _ = git(&["config", "user.name", "KUMO Dream"]);
    }
    let _ = git(&["add", "-A"]);
    let _ = git(&["commit", "-q", "--no-verify", "-m", msg]);
}

/// Safety rules appended to every Dream prompt so an external agent stays inside its sandbox.
pub const DREAM_SAFETY_RULES: &str = "\n\n## KUMO Dream safety rules (mandatory)\n- Work only inside this task folder. Do not read or modify files outside it (except read-only system tools).\n- Never run git push, open a PR, call gh release, publish a package, deploy anything, or run a command that spends money.\n- Never read, print, copy or commit secrets: no .env files, API keys, tokens, SSH keys or credential stores.\n- Keep changes minimal, tested and documented. Prefer small verifiable steps.\n- Before finishing, update NOTES.md with what you changed, how you tested it, and anything left over.\n";

/// Env vars that must never leak into an external Dream agent (KUMO secrets, publish/push tokens,
/// cloud credentials). Vendor LLM auth needed by the agent CLI itself (ANTHROPIC_*, CLAUDE_*,
/// OPENAI_*, CODEX_*) is kept so subscription/API logins continue to work.
pub fn should_strip_env(name: &str) -> bool {
    let up = name.to_uppercase();
    if ["ANTHROPIC_", "CLAUDE_", "OPENAI_", "CODEX_"]
        .iter()
        .any(|p| up.starts_with(p))
    {
        return false;
    }
    if up.starts_with("KUMO_") {
        return true;
    }
    if [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GIT_ASKPASS",
        "SSH_AUTH_SOCK",
        "SSH_AGENT_PID",
        "NPM_TOKEN",
        "NODE_AUTH_TOKEN",
        "CARGO_REGISTRY_TOKEN",
        "PYPI_TOKEN",
        "TWINE_PASSWORD",
        "TWINE_USERNAME",
        "DOCKER_CONFIG",
        "KUBECONFIG",
    ]
    .contains(&up.as_str())
    {
        return true;
    }
    if ["AWS_", "AZURE_", "GOOGLE_", "GCP_", "DOCKER_", "KUBE"]
        .iter()
        .any(|p| up.starts_with(p))
    {
        return true;
    }
    up.ends_with("_KEY")
        || up.ends_with("_SECRET")
        || up.ends_with("_TOKEN")
        || up.ends_with("_PASSWORD")
        || up.contains("PASSWORD")
}

/// Strip secrets from an outgoing agent command and pin safe defaults.
pub fn sanitize_agent_command(command: &mut Command, task_dir: &Path) {
    let strip: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| should_strip_env(k))
        .collect();
    for k in strip {
        command.env_remove(k);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("KUMO_DREAM", "1")
        .env("KUMO_SAFE", "1")
        .env("KUMO_TASK_DIR", task_dir);
}

/// Replace `{prompt}` / `{prompt_file}` with expansions of the `KUMO_PROMPT` / `KUMO_PROMPT_FILE`
/// environment variables, respecting the surrounding shell quoting context. The prompt text is
/// never inlined into the shell command itself, so newlines, quotes, `$()`, backticks or `;`
/// coming from notes/TODOs can never be executed as shell code. If the command has no
/// placeholder, `"${KUMO_PROMPT}"` is appended as a single argument.
pub fn substitute_prompt_placeholders(cmdline: &str) -> String {
    const PROMPT_VAR: &str = "${KUMO_PROMPT}";
    const FILE_VAR: &str = "${KUMO_PROMPT_FILE}";
    let mut out = String::with_capacity(cmdline.len() + 32);
    let mut quote: Option<char> = None;
    let mut chars = cmdline.char_indices().peekable();
    let mut any = false;
    while let Some((i, c)) = chars.next() {
        if quote != Some('\'') && c == '\\' {
            out.push(c);
            if let Some((_, n)) = chars.next() {
                out.push(n);
            }
            continue;
        }
        if c == '\'' && quote != Some('"') {
            quote = if quote == Some('\'') {
                None
            } else {
                Some('\'')
            };
            out.push(c);
            continue;
        }
        if c == '"' && quote != Some('\'') {
            quote = if quote == Some('"') { None } else { Some('"') };
            out.push(c);
            continue;
        }
        let rest = &cmdline[i..];
        let var = if rest.starts_with("{prompt_file}") {
            Some((FILE_VAR, "{prompt_file}".len()))
        } else if rest.starts_with("{prompt}") {
            Some((PROMPT_VAR, "{prompt}".len()))
        } else {
            None
        };
        if let Some((var, len)) = var {
            any = true;
            match quote {
                None => {
                    out.push('"');
                    out.push_str(var);
                    out.push('"');
                }
                Some('"') => out.push_str(var),
                Some('\'') => {
                    // close single quotes, expand inside double quotes, reopen single quotes
                    out.push('\'');
                    out.push('"');
                    out.push_str(var);
                    out.push('"');
                    out.push('\'');
                }
                _ => out.push_str(var),
            }
            for _ in 1..len {
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    if !any {
        out.push_str(" \"${KUMO_PROMPT}\"");
    }
    out
}

fn run_agent_timeout(
    cmdline: &str,
    prompt: &str,
    cwd: &Path,
    log_path: &Path,
    timeout: Duration,
) -> (String, String) {
    // always keep an up-to-date PROMPT.md and pass the prompt via environment, never via shell text
    let cwd_abs = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let pf = cwd_abs.join("PROMPT.md");
    let _ = std::fs::write(&pf, prompt);
    let full = substitute_prompt_placeholders(cmdline);
    let log_file = match std::fs::File::create(log_path) {
        Ok(f) => f,
        Err(e) => return ("failed".into(), format!("cannot create log: {e}")),
    };
    let log_err = match log_file.try_clone() {
        Ok(f) => f,
        Err(e) => return ("failed".into(), format!("cannot clone log: {e}")),
    };
    let mut command = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", &full]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", &full]);
        c
    };
    command
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));
    sanitize_agent_command(&mut command, cwd);
    // set after sanitizing: inherited KUMO_* vars are stripped, these two are intentional
    command
        .env("KUMO_PROMPT", prompt)
        .env("KUMO_PROMPT_FILE", &pf);
    match command.spawn() {
        Ok(mut child) => {
            let start = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => return ("done".into(), format!("exit status {status}")),
                    Ok(None) => {
                        if start.elapsed() >= timeout {
                            let _ = child.kill();
                            return (
                                "timeout".into(),
                                format!("killed after {}s", timeout.as_secs()),
                            );
                        }
                        std::thread::sleep(Duration::from_millis(700));
                    }
                    Err(e) => return ("failed".into(), format!("wait error: {e}")),
                }
            }
        }
        Err(e) => ("failed".into(), format!("spawn error: {e}")),
    }
}

pub fn parse_duration(s: &str) -> Result<Duration> {
    let s = s.trim().to_lowercase();
    let mut total = 0u64;
    let mut num = String::new();
    let mut any = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else {
            let n: u64 = num.parse().unwrap_or(0);
            num.clear();
            match ch {
                'h' => {
                    total += n * 3600;
                    any = true;
                }
                'm' => {
                    total += n * 60;
                    any = true;
                }
                's' => {
                    total += n;
                    any = true;
                }
                _ => {}
            }
        }
    }
    if !num.is_empty() {
        total += num.parse::<u64>().unwrap_or(0);
        any = true;
    }
    if !any {
        bail!("invalid duration (examples: 90m, 2h, 1h30m)");
    }
    Ok(Duration::from_secs(total))
}

fn until_deadline(until: &str) -> Option<Instant> {
    let (hh, mm) = until.trim().split_once(':')?;
    let hh: u32 = hh.trim().parse().ok()?;
    let mm: u32 = mm.trim().parse().ok()?;
    let now = Local::now();
    let mut target = now.date_naive().and_hms_opt(hh, mm, 0)?;
    if target <= now.naive_local() {
        target += chrono::Duration::days(1);
    }
    let dur = (target - now.naive_local()).to_std().ok()?;
    Some(Instant::now() + dur)
}

pub struct DreamOptions {
    pub workspace: Option<String>,
    pub until: Option<String>,
    pub duration: Option<String>,
    pub max_tasks: Option<usize>,
    pub dry_run: bool,
    pub agent: Option<String>,
    pub mock: bool,
}

pub struct DreamResult {
    pub day_dir: PathBuf,
    pub report_path: PathBuf,
    pub tasks: Vec<Task>,
    pub ideas_count: usize,
}

pub fn run_dream(cfg: &Config, opts: DreamOptions, lang: Lang) -> Result<DreamResult> {
    let log = |m: &str| println!("[kumo] {m}");
    let deadline = if let Some(u) = &opts.until {
        until_deadline(u)
    } else if let Some(d) = &opts.duration {
        parse_duration(d).ok().map(|d| Instant::now() + d)
    } else {
        None
    };
    let max_tasks = opts.max_tasks.unwrap_or(cfg.dream.max_tasks).max(1);
    let ideas = mine_ideas(cfg, opts.workspace.as_deref());
    let idea_count = ideas.len();
    log(&format!(
        "{}… {} {}",
        tr(lang, "dream.scanning"),
        idea_count,
        tr(lang, "dream.ideas_found")
    ));
    if ideas.is_empty() {
        bail!("{}", tr(lang, "dream.no_ideas"));
    }
    if opts.dry_run {
        log(tr(lang, "dream.dry_run"));
        for (i, idea) in ideas.iter().take(max_tasks).enumerate() {
            println!(
                "{:2}. [{}] {}  ({})",
                i + 1,
                idea.score,
                idea.title,
                idea.source
            );
        }
        log("dry run complete — nothing was executed");
        let day_dir = Config::home_path("dreams").join(Local::now().format("%Y-%m-%d").to_string());
        return Ok(DreamResult {
            day_dir,
            report_path: PathBuf::new(),
            tasks: Vec::new(),
            ideas_count: idea_count,
        });
    }
    let pick_ai = cfg.dream.use_ai_picker && !opts.mock && !cfg.ai.api_key.trim().is_empty();
    let mut tasks = if pick_ai {
        log(tr(lang, "dream.picking"));
        match ai_pick_tasks(cfg, &ideas, max_tasks, lang, &log) {
            Ok(t) => t,
            Err(e) => {
                log(&format!("AI picker unavailable ({e}); using local ranking"));
                ideas
                    .iter()
                    .take(max_tasks)
                    .enumerate()
                    .map(|(i, idea)| heuristic_task(i, idea))
                    .collect()
            }
        }
    } else {
        ideas
            .iter()
            .take(max_tasks)
            .enumerate()
            .map(|(i, idea)| heuristic_task(i, idea))
            .collect()
    };

    let day = Local::now().format("%Y-%m-%d").to_string();
    let day_dir = Config::home_path("dreams").join(&day);
    ensure_dir(&day_dir)?;
    let agent_cmd = opts.agent.clone().or_else(|| {
        if cfg.dream.agent_command.trim().is_empty() {
            None
        } else {
            Some(cfg.dream.agent_command.clone())
        }
    });
    let timeout = Duration::from_secs(cfg.dream.run_minutes.max(1) * 60);
    let agent_runs = if cfg!(target_os = "windows") {
        "cmd"
    } else {
        "sh"
    };
    let _ = agent_runs;
    log(&format!(
        "{} ({})",
        tr(lang, "dream.title"),
        if agent_cmd.is_some() {
            tr(lang, "dream.agent_run")
        } else {
            "spec-only"
        }
    ));

    for (idx, task) in tasks.iter_mut().enumerate() {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                log(tr(lang, "dream.budget_spent"));
                break;
            }
        }
        let slug = format!("{:02}-{}", idx + 1, slugify(&task.title));
        let folder = day_dir.join(&slug);
        ensure_dir(&folder)?;
        task.folder = folder.display().to_string();
        std::fs::write(
            folder.join("TASK.md"),
            format!(
                "# {}\n\n- id: {}\n- source: {}\n- score: {}\n\n{}\n",
                task.title, task.id, task.source, task.why, task.why
            ),
        )?;
        std::fs::write(folder.join("SPEC.md"), &task.spec)?;
        let plan_md = task
            .plan
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{}. {p}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        let safe_prompt = format!(
            "{}\n\n## Plan\n{}\n{}\n",
            task.prompt, plan_md, DREAM_SAFETY_RULES
        );
        std::fs::write(folder.join("PROMPT.md"), &safe_prompt)?;
        std::fs::write(
            folder.join("NOTES.md"),
            format!("# NOTES — {}\n\n- [ ] started\n", task.title),
        )?;
        git_checkpoint(&folder, "kumo dream: initial spec");
        log(&format!(
            "{}: {} ({})",
            tr(lang, "dream.task_start"),
            task.title,
            folder.display()
        ));
        if let Some(cmd) = &agent_cmd {
            // never give one task more time than what is left of tonight's budget
            let mut effective_timeout = timeout;
            if let Some(dl) = deadline {
                let remaining = dl.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    log(tr(lang, "dream.budget_spent"));
                    break;
                }
                effective_timeout = effective_timeout.min(remaining);
            }
            let (status, detail) = run_agent_timeout(
                cmd,
                &safe_prompt,
                &folder,
                &folder.join("agent.log"),
                effective_timeout,
            );
            task.status = status.clone();
            std::fs::write(
                folder.join("DONE.md"),
                format!(
                    "# DONE — {}\n\n- status: {}\n- detail: {}\n- log: agent.log\n",
                    task.title, status, detail
                ),
            )?;
            git_checkpoint(&folder, &format!("kumo dream: agent run ({status})"));
            log(&format!(
                "{}: {} — {}",
                tr(lang, "dream.task_done"),
                task.title,
                status
            ));
        } else {
            task.status = "spec-ready".into();
            std::fs::write(folder.join("DONE.md"), format!("# DONE — {}\n\n- status: spec-ready (no external agent command configured)\n- run a coding agent in this folder with PROMPT.md, then commit.\n", task.title))?;
            git_checkpoint(&folder, "kumo dream: spec ready");
            log(&format!(
                "{}: {} — spec-ready",
                tr(lang, "dream.task_done"),
                task.title
            ));
        }
    }
    if agent_cmd.is_none() {
        log(tr(lang, "dream.specs_only"));
    }
    let report_path = day_dir.join("REPORT.md");
    let report = render_report(&day, &tasks, idea_count, lang, &opts);
    std::fs::write(&report_path, report)?;
    log(&format!(
        "{}: {}",
        tr(lang, "dream.report"),
        report_path.display()
    ));
    log(tr(lang, "dream.finished"));
    Ok(DreamResult {
        day_dir,
        report_path,
        tasks,
        ideas_count: idea_count,
    })
}

fn git_commit_count(folder: &Path) -> usize {
    Command::new("git")
        .args(["rev-list", "--count", "HEAD"])
        .current_dir(folder)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

fn render_report(
    day: &str,
    tasks: &[Task],
    ideas_count: usize,
    lang: Lang,
    opts: &DreamOptions,
) -> String {
    let mut out = String::new();
    if lang.is_fa() {
        out.push_str(&format!("# گزارش صبحگاهی کومو — {day}\n\n"));
        out.push_str(&format!(
            "- ایده‌های بررسی‌شده: {ideas_count}\n- تسک‌های انتخاب‌شده: {}\n\n",
            tasks.len()
        ));
    } else {
        out.push_str(&format!("# KUMO Morning Report — {day}\n\n"));
        out.push_str(&format!(
            "- Ideas scanned: {ideas_count}\n- Tasks picked: {}\n\n",
            tasks.len()
        ));
    }
    for (i, t) in tasks.iter().enumerate() {
        let commits = if t.folder.is_empty() {
            0
        } else {
            git_commit_count(Path::new(&t.folder))
        };
        out.push_str(&format!(
            "## {}. {} — `{}`\n\n- **{}**: {}\n- **{}**: {}\n- **{}**: {}\n- **{}**: {}\n\n",
            i + 1,
            t.title,
            t.status,
            if lang.is_fa() { "چرا" } else { "why" },
            t.why,
            if lang.is_fa() { "پوشه" } else { "folder" },
            t.folder,
            if lang.is_fa() { "منبع" } else { "source" },
            t.source,
            if lang.is_fa() {
                "کامیت‌های محلی"
            } else {
                "local checkpoints"
            },
            commits
        ));
        if !t.plan.is_empty() {
            out.push_str(if lang.is_fa() {
                "### برنامه\n"
            } else {
                "### Plan\n"
            });
            for (j, p) in t.plan.iter().enumerate() {
                out.push_str(&format!("{}. {p}\n", j + 1));
            }
            out.push('\n');
        }
    }
    if opts.dry_run {
        out.push_str(if lang.is_fa() {
            "_اجرای آزمایشی_"
        } else {
            "_dry run_"
        });
    }
    out
}

pub fn latest_report() -> Option<(PathBuf, String)> {
    let root = Config::home_path("dreams");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs.iter().rev() {
        let r = d.join("REPORT.md");
        if r.exists() {
            if let Ok(txt) = std::fs::read_to_string(&r) {
                return Some((r, txt));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duration_and_slug() {
        assert_eq!(parse_duration("90m").unwrap().as_secs(), 5400);
        assert_eq!(parse_duration("1h30m").unwrap().as_secs(), 5400);
        assert!(parse_duration("nope").is_err());
        assert_eq!(slugify("Add a dark mode!"), "add-a-dark-mode");
    }
    #[test]
    fn prompt_substitution_is_shell_quote_aware_and_never_inlines_text() {
        assert_eq!(
            substitute_prompt_placeholders("claude -p \"{prompt}\""),
            "claude -p \"${KUMO_PROMPT}\""
        );
        assert_eq!(
            substitute_prompt_placeholders("claude -p {prompt}"),
            "claude -p \"${KUMO_PROMPT}\""
        );
        assert_eq!(
            substitute_prompt_placeholders("agent --prompt={prompt} --verbose"),
            "agent --prompt=\"${KUMO_PROMPT}\" --verbose"
        );
        assert_eq!(
            substitute_prompt_placeholders("agent --file '{prompt_file}'"),
            "agent --file ''\"${KUMO_PROMPT_FILE}\"''"
        );
        assert_eq!(
            substitute_prompt_placeholders("codex exec"),
            "codex exec \"${KUMO_PROMPT}\""
        );
        // both placeholders, prefix inside double quotes
        assert_eq!(
            substitute_prompt_placeholders("run \"read {prompt_file}: {prompt}\""),
            "run \"read ${KUMO_PROMPT_FILE}: ${KUMO_PROMPT}\""
        );
    }
    #[test]
    fn env_sanitizer_strips_tokens_and_keeps_vendor_llm_auth() {
        assert!(should_strip_env("KUMO_API_KEY"));
        assert!(should_strip_env("GH_TOKEN"));
        assert!(should_strip_env("GITHUB_TOKEN"));
        assert!(should_strip_env("AWS_SECRET_ACCESS_KEY"));
        assert!(should_strip_env("MY_SERVICE_TOKEN"));
        assert!(should_strip_env("DB_PASSWORD"));
        assert!(!should_strip_env("ANTHROPIC_API_KEY"));
        assert!(!should_strip_env("OPENAI_API_KEY"));
        assert!(!should_strip_env("PATH"));
        assert!(!should_strip_env("HOME"));
    }
    #[test]
    fn mines_code_todos_and_skips_build_dirs() {
        let dir = std::env::temp_dir().join(format!("kumo-dream-code-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "// TODO: add epub export support\nfn main() {}\n// FIXME: handle rotated bubbles\n// docs: markers like \"TODO:\" or 'FIXME(' are ignored\n",
        )
        .unwrap();
        std::fs::write(dir.join("target/debug/x.rs"), "// TODO: must be ignored\n").unwrap();
        let mut out = Vec::new();
        let mut seen = HashMap::new();
        mine_code_todos(&dir, &mut out, &mut seen);
        assert_eq!(out.len(), 2);
        assert!(out
            .iter()
            .any(|i| i.title.contains("add epub export support")));
        assert!(!out.iter().any(|i| i.title.contains("must be ignored")));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn scans_todo_lines() {
        let dir = std::env::temp_dir().join(format!("kumo-dream-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("TODO.md");
        std::fs::write(
            &f,
            "# Ideas\n- [ ] Add EPUB export\nTODO: Fix PDF splitter\n",
        )
        .unwrap();
        let mut out = Vec::new();
        let mut seen = HashMap::new();
        scan_markdown_file(&f, &mut out, &mut seen);
        assert_eq!(out.len(), 2);
        assert!(out.iter().any(|i| i.title.contains("EPUB")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
