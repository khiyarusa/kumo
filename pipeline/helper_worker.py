#!/usr/bin/env python3
"""helper-server worker: bounded extraction offload + delegated translation/render.

Runs on a helper host (`helper user@helper-host`) under strict systemd user cgroup caps. It has two roles:

  extract   — walks the active series from the END, extracts+prepares chapters not yet on
              main host, pushes prepared input via SSH/tar, and switches to the next queued
              series once the current one finishes publishing.
  translate — claims delegated (odd) prepared chapters on main host, pulls them, translates
              with the helper OpenCode tokenrouter key (never printed/committed), runs QA, renders
              the PDF, appends the KUMO end page and pushes the finished chapter back atomically
              (render.done written last). Switches to the next queued series automatically.

Both roles read their queue from pipeline/queue.json (same order as main host orchestrator).
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

BASE = Path(os.environ.get('KUMO_BASE') or Path(__file__).resolve().parent.parent).resolve()
os.environ.setdefault('KUMO_BASE', str(BASE))
sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (Paths, delegated_key, key_sort_tuple, load_env, load_series, log, now_iso,
                    patch_toml_section, read_json, write_json_atomic)
import helper_sync

DEFAULT_LLM_BASE = 'https://api.tokenrouter.com/v1'
DEFAULT_LLM_MODEL = 'deepseek/deepseek-v4.1-flash-1214-free'
OPENCODE_JSON = Path(os.path.expanduser('~/.config/opencode/opencode.json'))


def load_queue() -> list[str]:
    p = BASE / 'pipeline' / 'queue.json'
    try:
        d = json.loads(p.read_text())
        q = d.get('series') if isinstance(d, dict) else d
        return [str(x) for x in (q or []) if str(x).strip()]
    except Exception as e:  # noqa: BLE001
        log('M', f'queue load failed: {e}')
        return []


def helper_llm_env() -> dict:
    """Read the helper's own OpenCode tokenrouter key from local config (never logged)."""
    key = ''
    base = DEFAULT_LLM_BASE
    model = DEFAULT_LLM_MODEL
    try:
        cfg = json.loads(OPENCODE_JSON.read_text())
        prov = ((cfg.get('providers') or {}).get('tokenrouter-free')
                or (cfg.get('provider') or {}).get('tokenrouter-free') or {})
        settings = prov.get('settings') or {}
        key = str(settings.get('apiKey') or prov.get('apiKey') or '').strip()
        if settings.get('baseURL') or prov.get('baseURL'):
            base = str(settings.get('baseURL') or prov.get('baseURL')).rstrip('/')
    except Exception as e:  # noqa: BLE001
        log('M', f'opencode config read failed ({type(e).__name__}); falling back to .env')
    if not key:
        env = load_env(BASE)
        key = env.get('LLM_API_KEY', '')
        base = env.get('LLM_BASE_URL', base).rstrip('/') or base
        model = env.get('LLM_MODEL', model) or model
    if not key:
        raise RuntimeError('no tokenrouter API key available on a helper host')
    return {'KUMO_API_KEY': key, 'KUMO_BASE_URL': base, 'KUMO_MODEL': model}


def ensure_series_home(series, paths: Paths):
    home = paths.data / 'kumo-home'
    home.mkdir(parents=True, exist_ok=True)
    base_cfg = BASE / 'config.toml'
    cfg = home / 'config.toml'
    if base_cfg.exists():
        shutil.copy2(base_cfg, cfg)
    if not cfg.exists():
        cfg.write_text('language = "en"\ntarget_language = "fa"\n')
    txt = cfg.read_text()
    if 'target_language' not in txt:
        cfg.write_text(txt.rstrip() + '\n\n[general]\ntarget_language = "fa"\n')
    render_opts = series.data.get('render') or {}
    if isinstance(render_opts, dict) and render_opts:
        patch_toml_section(cfg, 'render', render_opts)
    tm = home / 'tm.json'
    if not tm.exists():
        if not helper_sync.pull_tm(series.id, tm):
            tm.write_text('[]\n')
    return home


def append_endpage(final: Path, base: Path):
    import fitz  # PyMuPDF
    doc = fitz.open(str(final))
    page = doc.new_page(width=540, height=960)
    endpage = base / 'assets' / 'endpage.png'
    if endpage.exists():
        page.insert_image(page.rect, filename=str(endpage), overlay=True)
    else:
        page.draw_rect(page.rect, fill=(0.05, 0.05, 0.08))
    tmp = final.with_suffix('.end.pdf')
    doc.save(str(tmp), garbage=3, deflate=True)
    doc.close()
    os.replace(tmp, final)


def run_cmd(cmd: list[str], env: dict, log_path: Path, timeout: int) -> int:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with open(log_path, 'a', encoding='utf-8') as lf:
        lf.write(f'\n[{now_iso()}] [M] $ {" ".join(str(x) for x in cmd)}\n')
        lf.flush()
        try:
            p = subprocess.run(cmd, env=env, cwd=str(BASE), stdout=lf, stderr=subprocess.STDOUT, timeout=timeout)
            return p.returncode
        except subprocess.TimeoutExpired:
            lf.write(f'\n[{now_iso()}] [M] TIMEOUT after {timeout}s\n')
            return 124


def tail(path: Path, n: int = 6) -> list[str]:
    try:
        return path.read_text(errors='replace').splitlines()[-n:]
    except Exception:  # noqa: BLE001
        return []


def run_qa(series, paths: Paths, key: str, bin_path: Path, env: dict, tag: str) -> dict:
    kd = paths.kumo(key)
    out = paths.out(key)
    p = subprocess.run(
        [str(bin_path), '--lang', 'en', 'qa', str(out), '--glossary', str(series.glossary), '--json'],
        env=env, cwd=str(BASE), capture_output=True, text=True, timeout=240,
    )
    try:
        report = json.loads(p.stdout)
    except Exception as e:  # noqa: BLE001
        raise RuntimeError(f'QA JSON parse failed: {e}: {p.stdout[:200]}')
    write_json_atomic(kd / 'qa.json', report)
    counts = report.get('by_kind', {}) or {}
    log(tag, f'ch{key}: QA — {report.get("pages")} page(s), {report.get("bubbles")} bubble(s), '
             f'{report.get("issues")} issue(s) {counts if counts else ""}')
    return report


def process_chapter(series, paths: Paths, key: str, env_all: dict, quality: str, min_font_floor: float,
                    home: Path | None = None) -> bool:
    tag = 'M'
    ch = paths.ch(key)
    kd = paths.kumo(key)
    inp = paths.inp(key)
    out = paths.out(key)
    if not helper_sync.pull_prepared(series.id, key, paths.mytrans):
        log(tag, f'ch{key}: pull_prepared failed')
        return False
    if not (inp.exists() and (kd / 'prepare.ok').exists()):
        log(tag, f'ch{key}: pulled chapter incomplete — skipping')
        return False
    home = home or ensure_series_home(series, paths)
    env = {**env_all, 'KUMO_BASE': str(BASE), 'KUMO_HOME': str(home), 'PYTHONUNBUFFERED': '1'}
    bin_path = BASE / 'bin' / 'kumo'
    meta_prep = read_json(kd / 'prepare.json', {}) or {}
    log(tag, f'ch{key}: helper translate start ({meta_prep.get("pages")} pages / {meta_prep.get("bubbles")} bubbles, quality {quality})')

    translate_cmd = [str(bin_path), '--lang', 'en', 'translate', str(inp), '-o', str(out),
                     '--quality', quality, '--formats', 'pdf', '--translate-only',
                     '--glossary', str(series.glossary), '--bible', str(series.bible),
                     '--series', series.series_name]
    qa_report = None
    rep = None
    for full_try in range(1, 3):
        ok = False
        for attempt in range(1, 7):
            log(tag, f'ch{key}: KUMO ultra translate-only (attempt {attempt})')
            rc = run_cmd(translate_cmd, env, kd / 'translate.log', timeout=1800)
            if rc == 0 and (out / 'kumo-report.json').exists():
                ok = True
                break
            log(tag, f'ch{key}: translate attempt {attempt} failed rc={rc}')
            for ln in tail(kd / 'translate.log'):
                log(tag, f'  | {ln[:180]}')
            time.sleep(min(120, 15 * attempt))
        if not ok:
            helper_sync.push_marker(series.id, key, 'translate_blocked.json',
                                 {'chapter': key, 'at': now_iso(), 'error': 'translate failed permanently', 'worker': 'helper'})
            log(tag, f'ch{key}: translate failed permanently — marked blocked')
            return False
        rep = read_json(out / 'kumo-report.json', {}) or {}
        qa_report = run_qa(series, paths, key, bin_path, env, tag)
        counts = qa_report.get('by_kind', {}) or {}
        blocking = {k: v for k, v in counts.items() if k != 'duplicate'}
        if not blocking:
            if counts:
                write_json_atomic(kd / 'qa_duplicate_warnings.json',
                                  {'chapter': key, 'issues': counts, 'details': qa_report.get('details', [])[:30]})
            break
        if full_try == 1:
            log(tag, f'ch{key}: QA blocking issues {blocking} — retrying with a fresh translation')
            shutil.rmtree(out, ignore_errors=True)
            time.sleep(4)
            continue
        blocker = {'chapter': key, 'at': now_iso(), 'issues': counts,
                   'details': qa_report.get('details', [])[:40], 'worker': 'helper'}
        write_json_atomic(kd / 'qa_blocked.json', blocker)
        helper_sync.push_marker(series.id, key, 'qa_blocked.json', blocker)
        log(tag, f'ch{key}: BLOCKED on QA {blocking} — marked blocked for review')
        return False

    log(tag, f'ch{key}: translate done — {rep.get("bubbles")} bubbles, {rep.get("translated")} AI lines, '
             f'{rep.get("tm_hits")} TM hits, quality {rep.get("quality_mode")}, QA left {rep.get("qa_remaining")}')
    info = {**{k: rep.get(k) for k in ('pages', 'bubbles', 'translated', 'tm_hits', 'min_font',
                                       'shortened', 'quality_mode', 'qa_remaining', 'duration_secs')},
            'at': now_iso(), 'qa_issues': qa_report.get('issues'), 'worker': 'helper'}
    write_json_atomic(kd / 'translate.done', info)

    render_cmd = [str(bin_path), '--lang', 'en', 'translate', str(inp), '-o', str(out),
                  '--quality', quality, '--formats', 'pdf',
                  '--glossary', str(series.glossary), '--bible', str(series.bible),
                  '--series', series.series_name]
    ok = False
    for attempt in range(1, 5):
        log(tag, f'ch{key}: KUMO render from cache (attempt {attempt})')
        rc = run_cmd(render_cmd, env, kd / 'render.log', timeout=600)
        src_pdf = out / f'chapter-{key}-fa.pdf'
        if rc == 0 and src_pdf.exists() and src_pdf.stat().st_size > 50_000:
            ok = True
            break
        log(tag, f'ch{key}: render attempt {attempt} failed rc={rc}')
        for ln in tail(kd / 'render.log'):
            log(tag, f'  | {ln[:180]}')
        time.sleep(10 * attempt)
    if not ok:
        helper_sync.push_marker(series.id, key, 'render_blocked.json',
                             {'chapter': key, 'at': now_iso(), 'error': 'render failed permanently', 'worker': 'helper'})
        log(tag, f'ch{key}: render failed permanently — marked blocked')
        return False
    rep2 = read_json(out / 'kumo-report.json', {}) or {}
    min_font = float(rep2.get('min_font') or 0.0)
    qa_rem = int(rep2.get('qa_remaining') or 0)
    counts = qa_report.get('by_kind', {}) or {}
    blocking_qa = {k: v for k, v in counts.items() if k != 'duplicate'}
    qa_bad = bool(blocking_qa) or (qa_rem > 0 and not (kd / "qa.json").exists())
    if qa_bad or min_font < min_font_floor:
        meta = {'at': now_iso(), 'min_font': min_font, 'qa_remaining': qa_rem,
                'qa_blocking': blocking_qa, 'shortened': rep2.get('shortened'), 'bubbles': rep2.get('bubbles'),
                'worker': 'helper'}
        write_json_atomic(kd / 'render_blocked.json', meta)
        helper_sync.push_marker(series.id, key, 'render_blocked.json', meta)
        log(tag, f'ch{key}: BLOCKED at render {meta}')
        return False
    final = paths.final_pdf(key)
    final.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src_pdf, final)
    append_endpage(final, BASE)
    meta = {'at': now_iso(), 'pdf': str(final), 'size': final.stat().st_size, 'pages': rep2.get('pages'),
            'min_font': min_font, 'shortened': rep2.get('shortened'), 'qa_remaining': qa_rem,
            'bubbles': rep2.get('bubbles'), 'worker': 'helper'}
    write_json_atomic(kd / 'render.done', meta)
    pushed = False
    for attempt in range(1, 4):
        if helper_sync.push_translated(series.id, key, ch, final.name, meta):
            pushed = True
            break
        log(tag, f'ch{key}: push_translated attempt {attempt} failed')
        time.sleep(5 * attempt)
    if not pushed:
        log(tag, f'ch{key}: PUSH FAILED — keeping local output for a later retry')
        return False
    log(tag, f'ch{key}: DONE & PUSHED — {final.name} ({final.stat().st_size} bytes, min font {min_font:.2f}px)')
    if not os.environ.get('KUMO_HELPER_KEEP_LOCAL'):
        shutil.rmtree(ch, ignore_errors=True)
    return True


_active_lock = threading.Lock()
_active_cache: dict = {'at': 0.0, 'sid': None}


def active_series(queue: list[str], max_age: float = 8.0) -> str | None:
    with _active_lock:
        now = time.time()
        if now - _active_cache['at'] < max_age:
            return _active_cache['sid']
    sid = None
    for cand in queue:
        st = helper_sync.remote_state(cand)
        if st.get('status') == 'finished':
            continue
        sid = cand
        break
    with _active_lock:
        _active_cache.update(at=time.time(), sid=sid)
    return sid


def worker_home(series, paths: Paths, slot: int) -> Path:
    """Per-slot KUMO home (config + TM copy), reset whenever the active series changes."""
    master = paths.data / 'kumo-home'
    home = paths.data / f'kumo-w{slot}'
    marker = home / '.series'
    cur = ''
    try:
        cur = marker.read_text().strip()
    except Exception:  # noqa: BLE001
        pass
    if cur != series.id or not (home / 'config.toml').exists():
        shutil.rmtree(home, ignore_errors=True)
        home.mkdir(parents=True, exist_ok=True)
        for fn in ('config.toml', 'tm.json'):
            if (master / fn).exists():
                shutil.copy2(master / fn, home / fn)
        marker.write_text(series.id)
    elif (master / 'config.toml').exists():
        # keep typography/AI settings in sync with the master config (e.g. disable_thinking)
        shutil.copy2(master / 'config.toml', home / 'config.toml')
    return home


def role_translate(queue: list[str], quality_default: str, once: bool = False):
    env_all = {**os.environ, **load_env(BASE), **helper_llm_env()}
    nworkers = 1 if once else max(1, int(os.environ.get('HELPER_TRANSLATE_WORKERS', '3')))
    master_ready: set[str] = set()
    master_lock = threading.Lock()

    def master_paths(series):
        with master_lock:
            paths = Paths(series)
            if series.id not in master_ready:
                ensure_series_home(series, paths)
                master_ready.add(series.id)
                log('M', f'translate: active series {series.id} (master home ready)')
            return paths

    def worker(slot: int):
        while True:
            try:
                sid = active_series(queue)
                if sid is None:
                    if once:
                        return
                    time.sleep(10)
                    continue
                series = load_series(sid)
                paths = master_paths(series)
                quality = str(series.translation.get('quality') or quality_default)
                floor = float(series.translation.get('min_font_floor', 9.0))
                cands = [k for k in helper_sync.remote_candidates(sid) if delegated_key(series, k)]
                cands.sort(key=key_sort_tuple)
                key = None
                for c in cands:
                    if helper_sync.claim(sid, c):
                        key = c
                        break
                if key is None:
                    if once:
                        return
                    time.sleep(4)
                    continue
                try:
                    home = worker_home(series, paths, slot)
                    log('M', f'ch{key}: slot {slot} claimed for helper translate+render')
                    process_chapter(series, paths, key, env_all, quality, floor, home=home)
                finally:
                    helper_sync.release_claim(sid, key)
                if once:
                    return
            except Exception as e:  # noqa: BLE001
                log('M', f'translate slot {slot} error: {e}')
                traceback.print_exc()
                time.sleep(10)

    if once:
        worker(0)
        return
    log('M', f'translate: starting {nworkers} concurrent chapter worker(s)')
    threads = [threading.Thread(target=worker, args=(i,), name=f'MT{i}', daemon=True) for i in range(1, nworkers + 1)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()


def role_extract(queue: list[str], once: bool = False):
    page_conc = int(os.environ.get('HELPER_PAGE_CONCURRENCY', '2'))
    nworkers = int(os.environ.get('HELPER_EXTRACT_WORKERS', '2'))
    script = Path(__file__).resolve().parent / 'offload_worker.py'
    while True:
        sid = active_series(queue)
        if sid is None:
            log('M', 'extract: queue complete — sleeping')
            time.sleep(60)
            continue
        try:
            log('M', f'extract: active series {sid} — running descending push-main offload')
            env = {**os.environ, 'KUMO_BASE': str(BASE), 'PYTHONUNBUFFERED': '1'}
            rc = subprocess.run([sys.executable, '-u', str(script), '--series', sid, '--reverse',
                                 '--push-main', '--workers', str(nworkers), '--page-concurrency', str(page_conc)],
                                env=env, cwd=str(BASE)).returncode
            log('M', f'extract: offload {sid} exited rc={rc}')
            if once:
                return
            cache = read_json(BASE / 'data' / sid / 'chapters.json', {}) or {}
            keys = [c['key'] for c in (cache.get('chapters') or [])]
            existing = helper_sync.remote_existing_keys(sid)
            if keys and set(keys) <= existing:
                log('M', f'extract: {sid}: all {len(keys)} chapters present on main host — waiting for finish')
                while helper_sync.remote_state(sid).get('status') != 'finished':
                    time.sleep(30)
                log('M', f'extract: {sid}: finished — moving to next series')
            else:
                time.sleep(15)
        except Exception as e:  # noqa: BLE001
            log('M', f'extract loop error: {e}')
            traceback.print_exc()
            time.sleep(15)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('role', choices=['extract', 'translate'])
    ap.add_argument('--quality', default='ultra')
    ap.add_argument('--once', action='store_true', help='process one chapter/run then exit (testing)')
    args = ap.parse_args()
    queue = load_queue()
    if not queue:
        raise SystemExit('empty queue (pipeline/queue.json)')
    log('M', f'helper worker role={args.role} base={BASE} queue={queue}')
    if args.role == 'translate':
        # fail fast if the helper tokenrouter key cannot be read
        llm = helper_llm_env()
        log('M', f'translate: model={llm["KUMO_MODEL"]} base_url={llm["KUMO_BASE_URL"]} key_len={len(llm["KUMO_API_KEY"])}')
        role_translate(queue, args.quality, args.once)
    else:
        role_extract(queue, args.once)


if __name__ == '__main__':
    main()
