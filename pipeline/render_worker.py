#!/usr/bin/env python3
"""Render-only helper worker (runs on a helper host and helper A).

Rendering is CPU-bound; main host has only 2 vCPUs shared with translation. Helper hosts
claim chapters that are already translated (translate.done, no render.done) from main host's
shared `work/<series>/render_claims/` queue, pull the prepared input + translated annotation cache
over SSH, render the PDF from cache with the local KUMO binary, append the end page, and push the
final PDF + render.done back atomically (push_translated writes render.done last).

Quality gates match the main runner (min_font floor + QA counts). No translation or LLM calls are
made except the optional auto-shorten overflow pass (skipped gracefully when no API key exists).
"""
from __future__ import annotations

import argparse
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
from common import (Paths, key_sort_tuple, load_env, load_series, log, now_iso, patch_toml_section,
                    read_json, write_json_atomic)
import helper_sync

_active_lock = threading.Lock()
_active_cache: dict = {'at': 0.0, 'sid': None}


def load_queue() -> list[str]:
    p = BASE / 'pipeline' / 'queue.json'
    try:
        d = read_json(p, {}) or {}
        q = d.get('series') if isinstance(d, dict) else d
        return [str(x) for x in (q or []) if str(x).strip()]
    except Exception:  # noqa: BLE001
        return ['tbate', 'jjk', 'chainsaw-man']


def active_series(queue: list[str], max_age: float = 10.0) -> str | None:
    with _active_lock:
        if time.time() - _active_cache['at'] < max_age:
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


def render_home(series, paths: Paths, slot: int) -> Path:
    home = paths.data / f'kumo-render-w{slot}'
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
    patch_toml_section(cfg, 'style', {'auto_shorten': False})
    if not (home / 'tm.json').exists():
        (home / 'tm.json').write_text('[]\n')
    return home


def append_endpage(final: Path):
    import fitz  # PyMuPDF
    doc = fitz.open(str(final))
    page = doc.new_page(width=540, height=960)
    endpage = BASE / 'assets' / 'endpage.png'
    if endpage.exists():
        page.insert_image(page.rect, filename=str(endpage), overlay=True)
    else:
        page.draw_rect(page.rect, fill=(0.05, 0.05, 0.08))
    tmp = final.with_suffix('.end.pdf')
    doc.save(str(tmp), garbage=3, deflate=True)
    doc.close()
    os.replace(tmp, final)


def tail(path: Path, n: int = 6) -> list[str]:
    try:
        return path.read_text(errors='replace').splitlines()[-n:]
    except Exception:  # noqa: BLE001
        return []


def run_cmd(cmd: list[str], env: dict, log_path: Path, timeout: int) -> int:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with open(log_path, 'a', encoding='utf-8') as lf:
        lf.write(f'\n[{now_iso()}] [RW] $ {" ".join(str(x) for x in cmd)}\n')
        lf.flush()
        try:
            p = subprocess.run(cmd, env=env, cwd=str(BASE), stdout=lf, stderr=subprocess.STDOUT, timeout=timeout)
            return p.returncode
        except subprocess.TimeoutExpired:
            lf.write(f'\n[{now_iso()}] [RW] TIMEOUT after {timeout}s\n')
            return 124


def process_render(series, paths: Paths, key: str, slot: int, quality: str, floor: float, env_base: dict) -> bool:
    tag = f'RW{slot}'
    if not helper_sync.pull_prepared(series.id, key, paths.mytrans):
        log(tag, f'ch{key}: pull_prepared failed')
        return False
    ch = paths.ch(key)
    kd = paths.kumo(key)
    inp = paths.inp(key)
    out = paths.out(key)
    if not (inp.exists() and (kd / 'translate.done').exists()):
        log(tag, f'ch{key}: pulled chapter incomplete — skipping')
        return False
    home = render_home(series, paths, slot)
    env = {**env_base, 'KUMO_BASE': str(BASE), 'KUMO_HOME': str(home), 'PYTHONUNBUFFERED': '1'}
    bin_path = BASE / 'bin' / 'kumo'
    log(tag, f'ch{key}: rendering from cache')
    cmd = [str(bin_path), '--lang', 'en', 'translate', str(inp), '-o', str(out),
           '--quality', quality, '--formats', 'pdf',
           '--glossary', str(series.glossary), '--bible', str(series.bible),
           '--series', series.series_name]
    ok = False
    for attempt in range(1, 5):
        rc = run_cmd(cmd, env, kd / 'render.log', timeout=600)
        src_pdf = out / f'chapter-{key}-fa.pdf'
        if rc == 0 and src_pdf.exists() and src_pdf.stat().st_size > 50_000:
            ok = True
            break
        log(tag, f'ch{key}: render attempt {attempt} failed rc={rc}')
        for ln in tail(kd / 'render.log'):
            log(tag, f'  | {ln[:170]}')
        time.sleep(6 * attempt)
    if not ok:
        # transient render failure: release the claim so it can be retried (no permanent marker)
        log(tag, f'ch{key}: render failed — leaving for retry')
        return False
    rep = read_json(out / 'kumo-report.json', {}) or {}
    min_font = float(rep.get('min_font') or 0.0)
    qa_rem = int(rep.get('qa_remaining') or 0)
    qa_ext = read_json(kd / 'qa.json', {}) or {}
    counts = qa_ext.get('by_kind', {}) or {}
    blocking_qa = {k: v for k, v in counts.items() if k != 'duplicate'}
    qa_bad = bool(blocking_qa) or (qa_rem > 0 and not (kd / "qa.json").exists())
    if qa_bad or min_font < floor:
        meta = {'at': now_iso(), 'min_font': min_font, 'qa_remaining': qa_rem,
                'qa_blocking': blocking_qa, 'shortened': rep.get('shortened'),
                'bubbles': rep.get('bubbles'), 'worker': f'render-{slot}'}
        write_json_atomic(kd / 'render_blocked.json', meta)
        helper_sync.push_marker(series.id, key, 'render_blocked.json', meta)
        log(tag, f'ch{key}: BLOCKED at render {meta}')
        return False
    final = paths.final_pdf(key)
    final.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src_pdf, final)
    try:
        append_endpage(final)
    except Exception as e:  # noqa: BLE001
        log(tag, f'ch{key}: end page append failed ({e}) — pushing without end page')
    meta = {'at': now_iso(), 'pdf': str(final), 'size': final.stat().st_size, 'pages': rep.get('pages'),
            'min_font': min_font, 'shortened': rep.get('shortened'), 'qa_remaining': qa_rem,
            'bubbles': rep.get('bubbles'), 'worker': f'render-{BASE.name}'}
    write_json_atomic(kd / 'render.done', meta)
    pushed = False
    for attempt in range(1, 4):
        if helper_sync.push_translated(series.id, key, ch, final.name, meta,
                                    claim_dir=helper_sync.remote_render_claims(series.id)):
            pushed = True
            break
        log(tag, f'ch{key}: push attempt {attempt} failed')
        time.sleep(4 * attempt)
    if not pushed:
        log(tag, f'ch{key}: PUSH FAILED — keeping local output')
        return False
    log(tag, f'ch{key}: RENDER DONE & PUSHED — {final.name} ({final.stat().st_size} bytes, min font {min_font:.2f}px)')
    shutil.rmtree(ch, ignore_errors=True)
    return True


def worker_loop(slot: int, queue: list[str], once: bool = False):
    tag = f'RW{slot}'
    envf = load_env(BASE)
    env_base = {**os.environ, 'PYTHONUNBUFFERED': '1'}
    # Prefer this host's own OpenCode tokenrouter key when present (helper), else base .env key.
    try:
        import json
        oc = Path(os.path.expanduser('~/.config/opencode/opencode.json'))
        if oc.exists():
            cfg = json.loads(oc.read_text())
            prov = ((cfg.get('providers') or {}).get('tokenrouter-free')
                    or (cfg.get('provider') or {}).get('tokenrouter-free') or {})
            st = prov.get('settings') or {}
            key = str(st.get('apiKey') or prov.get('apiKey') or '').strip()
            if key:
                env_base['KUMO_API_KEY'] = key
                env_base['KUMO_BASE_URL'] = str(st.get('baseURL') or prov.get('baseURL') or 'https://api.tokenrouter.com/v1').rstrip('/')
                env_base['KUMO_MODEL'] = 'deepseek/deepseek-v4.1-flash-1214-free'
    except Exception:  # noqa: BLE001
        pass
    if not env_base.get('KUMO_API_KEY') and envf.get('LLM_API_KEY'):
        env_base['KUMO_API_KEY'] = envf['LLM_API_KEY']
        env_base['KUMO_BASE_URL'] = envf.get('LLM_BASE_URL', '')
        env_base['KUMO_MODEL'] = envf.get('LLM_MODEL', '')
    while True:
        try:
            sid = active_series(queue)
            if sid is None:
                if once:
                    return
                time.sleep(12)
                continue
            series = load_series(sid)
            paths = Paths(series)
            paths.mytrans.mkdir(parents=True, exist_ok=True)
            quality = str(series.translation.get('quality') or 'ultra')
            floor = float(series.translation.get('min_font_floor', 9.0))
            cands = helper_sync.remote_render_candidates(sid)
            cands.sort(key=key_sort_tuple)
            key = None
            for c in cands:
                if helper_sync.render_claim(sid, c):
                    key = c
                    break
            if key is None:
                if once:
                    return
                time.sleep(4)
                continue
            try:
                log(tag, f'ch{key}: claimed for render offload')
                process_render(series, paths, key, slot, quality, floor, env_base)
            finally:
                helper_sync.release_render_claim(sid, key)
            if once:
                return
        except Exception as e:  # noqa: BLE001
            log(tag, f'render loop error: {e}')
            traceback.print_exc()
            time.sleep(8)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--workers', type=int, default=int(os.environ.get('RENDER_WORKERS', '1')))
    ap.add_argument('--once', action='store_true')
    args = ap.parse_args()
    queue = load_queue()
    log('RW', f'render worker start — base={BASE} queue={queue} workers={args.workers}')
    if args.once:
        worker_loop(1, queue, once=True)
        return
    threads = [threading.Thread(target=worker_loop, args=(i, queue), name=f'RW{i}', daemon=True)
               for i in range(1, args.workers + 1)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()


if __name__ == '__main__':
    main()
