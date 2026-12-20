#!/usr/bin/env python3
"""KUMO multi-series production runner (manhwa / manga / novel).

Per series work layout:
  work/<series>/mytrans/ch<key>/...   chapter workspace (raw extract, KUMO input/out, markers)
  data/<series>/kumo-home/tm.json     master translation memory for the series
  data/<series>/state.json            live runner state
  data/<series>/published.json        published chapter tracker

Supports:
  * local OCR extraction (extract_comic.py) or external offloaded extraction (KUMO_EXTERNAL_EXTRACT=1)
  * parallel translation workers, ordered single renderer, ordered publisher
  * comic/manhwa/manga (image) and novel adapters
"""
from __future__ import annotations

import argparse
import fcntl
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (Kuru, Paths, delegated_key, key_from_chapter, key_sort_tuple, load_env, load_series,
                    log, now_iso, patch_toml_section, read_json, series_chapter_list, tail_lines, write_json_atomic)

# --------------------------------------------------------------------------- globals (set in main)
SERIES = None
PATHS = None
BIN = None
ENV = {}
BASE_ENV = {}
CHAPTERS: list[str] = []
CLAIMS: dict[str, str] = {}
RENDER_CLAIMS: set[str] = set()
RENDER_WORKERS = 2
BLOCKED: dict[str, dict] = {}
STATE_LOCK = threading.Lock()
SCHED_LOCK = threading.Lock()
TM_LOCK = threading.Lock()
STOP = threading.Event()
STATE: dict = {}
PUBLISHED: set[str] = set()
WORKERS = 6
QUALITY = 'ultra'
MIN_FONT_FLOOR = 9.0
EXTERNAL_EXTRACT = False
NO_PUBLISH = False
MOCK = False


def update_state(**kw):
    with STATE_LOCK:
        STATE.update(kw)
        STATE['updated_at'] = now_iso()
        write_json_atomic(PATHS.state, STATE)


def update_worker(wid: str, key: str | None, stage: str):
    with STATE_LOCK:
        STATE.setdefault('workers', {})[wid] = {'chapter': key, 'stage': stage, 'updated_at': now_iso()}
        STATE['updated_at'] = now_iso()
        write_json_atomic(PATHS.state, STATE)


def kumo_env(home: Path) -> dict:
    e = os.environ.copy()
    e['KUMO_HOME'] = str(home)
    e['KUMO_API_KEY'] = ENV.get('LLM_API_KEY', '')
    e['KUMO_BASE_URL'] = ENV.get('LLM_BASE_URL', '').rstrip('/')
    e['KUMO_MODEL'] = ENV.get('LLM_MODEL', '')
    e['PYTHONUNBUFFERED'] = '1'
    return e


def ensure_master_home(reset: bool = False):
    home = PATHS.home
    if reset and home.exists():
        shutil.rmtree(home, ignore_errors=True)
    home.mkdir(parents=True, exist_ok=True)
    cfg = home / 'config.toml'
    if not cfg.exists():
        for cand in (PATHS.base / 'data' / 'kumo-home' / 'config.toml', PATHS.base / 'data' / 'tbate' / 'kumo-home' / 'config.toml', PATHS.base / 'config.toml'):
            if cand.exists():
                shutil.copy2(cand, cfg)
                break
    if not (home / 'tm.json').exists():
        (home / 'tm.json').write_text('[]\n')
    # keep target language Persian if the copied config lacks it
    if cfg.exists():
        txt = cfg.read_text()
        if 'target_language' not in txt:
            cfg.write_text(txt.rstrip() + '\n\n[general]\ntarget_language = "fa"\n')
        # per-series typography / story-tone preset (from series.json `render` block)
        render_opts = SERIES.data.get('render') or {}
        if isinstance(render_opts, dict) and render_opts:
            patch_toml_section(cfg, 'render', render_opts)


def ensure_worker_home(home: Path, reset: bool = False):
    if reset and home.exists():
        shutil.rmtree(home, ignore_errors=True)
    home.mkdir(parents=True, exist_ok=True)
    for fn in ('config.toml', 'tm.json'):
        src = PATHS.home / fn
        if src.exists() and not (home / fn).exists():
            shutil.copy2(src, home / fn)


def sync_worker_tm(home: Path):
    with TM_LOCK:
        tm = PATHS.home / 'tm.json'
        if tm.exists():
            tmp = home / 'tm.json.sync'
            shutil.copy2(tm, tmp)
            os.replace(tmp, home / 'tm.json')


def _norm_tm(s: str) -> str:
    s = re.sub(r'\s+', ' ', (s or '').strip().lower())
    return s.replace('\u2019', "'").replace('\u2018', "'").replace('\u201c', '"').replace('\u201d', '"').strip('"\'')


def merge_worker_tm(home: Path, tag: str):
    wp = home / 'tm.json'
    if not wp.exists():
        return
    with TM_LOCK:
        mp = PATHS.home / 'tm.json'
        try:
            master = json.loads(mp.read_text()) if mp.exists() else []
            worker = json.loads(wp.read_text())
        except Exception as e:  # noqa: BLE001
            log(tag, f'TM merge skipped: {e}')
            return
        by = {}
        for e in master:
            if isinstance(e, dict):
                by[(str(e.get('target', 'fa')).lower(), str(e.get('kind', 'speech')).lower(), _norm_tm(e.get('source', '')))] = e
        added = 0
        for e in worker:
            if not isinstance(e, dict):
                continue
            k = (str(e.get('target', 'fa')).lower(), str(e.get('kind', 'speech')).lower(), _norm_tm(e.get('source', '')))
            old = by.get(k)
            if old is None or str(e.get('updated', '')) > str(old.get('updated', '')):
                if old is None:
                    added += 1
                by[k] = e
        tmp = mp.with_suffix('.tmp')
        tmp.write_text(json.dumps(list(by.values()), ensure_ascii=False, indent=1) + '\n')
        os.replace(tmp, mp)
        log(tag, f'TM merged (+{added}, total {len(by)})')


def run_to_log(cmd: list[str], env: dict, log_path: Path, tag: str | None = None, timeout: int | None = None) -> int:
    log_path.parent.mkdir(parents=True, exist_ok=True)
    with open(log_path, 'a', encoding='utf-8') as lf:
        if tag:
            lf.write(f'\n[{now_iso()}] [{tag}] $ {" ".join(str(x) for x in cmd)}\n')
            lf.flush()
        try:
            p = subprocess.run(cmd, env=env, cwd=str(PATHS.base), stdout=lf, stderr=subprocess.STDOUT, timeout=timeout)
            return p.returncode
        except subprocess.TimeoutExpired:
            lf.write(f'\n[{now_iso()}] [{tag}] TIMEOUT after {timeout}s\n')
            return 124


# --------------------------------------------------------------------------- markers
def published_done(key: str) -> bool:
    return key in PUBLISHED


def mark_blocked(key: str, stage: str, info: dict):
    with SCHED_LOCK:
        BLOCKED[key] = {'stage': stage, **info}
    write_json_atomic(PATHS.kumo(key) / f'{stage}_blocked.json', {'chapter': key, 'stage': stage, **info})
    update_state(status='blocked', stage=stage, current_chapter=key, blocked={'chapter': key, 'stage': stage, **info})
    log('P', f'ch{key}: BLOCKED at {stage} — {info}')
    STOP.set()


def extract_ok(key: str) -> bool:
    return (PATHS.ch(key) / 'extract.ok').exists() and (PATHS.ch(key) / 'extract.json').exists()


def prepared_ok(key: str) -> bool:
    kd = PATHS.kumo(key)
    pj = kd / 'prepare.json'
    ok = kd / 'prepare.ok'
    if not pj.exists() or not ok.exists():
        return False
    meta = read_json(pj, {}) or {}
    if SERIES.kind == 'novel':
        return (PATHS.inp(key) / 'chapter.txt').exists()
    imgs = meta.get('images') or []
    pages = int(meta.get('pages') or 0)
    return bool(pages) and len(imgs) == pages and all((PATHS.inp(key) / x).exists() for x in imgs)


def translate_done(key: str) -> bool:
    return (PATHS.kumo(key) / 'translate.done').exists()


def render_done(key: str) -> bool:
    return (PATHS.kumo(key) / 'render.done').exists()


def final_pdf(key: str) -> Path:
    return PATHS.final_pdf(key)


def bible_for(key: str) -> Path:
    return SERIES.bible


# --------------------------------------------------------------------------- extraction / preparation
def extract_and_prepare(key: str, tag: str, prefetch_limit: int | None = None) -> bool:
    """Ensure extraction + preparation for one chapter. Returns True when prepared."""
    work = PATHS.ch(key)
    kd = PATHS.kumo(key)
    work.mkdir(parents=True, exist_ok=True)
    kd.mkdir(parents=True, exist_ok=True)
    if SERIES.kind == 'novel':
        if not extract_ok(key) or not prepared_ok(key):
            for attempt in range(1, 5):
                if STOP.is_set():
                    return False
                log(tag, f'ch{key}: extracting novel text (attempt {attempt})')
                rc = run_to_log([sys.executable, '-u', str(Path(__file__).parent / 'extract_novel.py'), '--series', SERIES.id, '--chapter', key, '--force'],
                                BASE_ENV, work / 'extract.log', tag)
                if rc == 0 and extract_ok(key):
                    break
                log(tag, f'ch{key}: novel extraction failed rc={rc}')
                time.sleep(min(60, 8 * attempt))
            else:
                write_json_atomic(work / 'extract_failed.json', {'at': now_iso()})
                mark_blocked(key, 'extract', {'error': 'novel extraction failed'})
                return False
        return prepared_ok(key)
    if not extract_ok(key):
        for attempt in range(1, 4):
            if STOP.is_set():
                return False
            log(tag, f'ch{key}: extracting comic pages/OCR (attempt {attempt})')
            rc = run_to_log([sys.executable, '-u', str(Path(__file__).parent / 'extract_comic.py'), '--series', SERIES.id, '--chapter', key],
                            BASE_ENV, work / 'extract.log', tag)
            if rc == 0 and extract_ok(key):
                break
            log(tag, f'ch{key}: extract failed rc={rc}')
            for ln in tail_lines(work / 'extract.log', 4):
                log(tag, f'  | {ln[:180]}')
            time.sleep(min(60, 10 * attempt))
        else:
            write_json_atomic(work / 'extract_failed.json', {'at': now_iso()})
            mark_blocked(key, 'extract', {'error': 'comic extraction failed'})
            return False
    if not prepared_ok(key):
        for attempt in range(1, 4):
            if STOP.is_set():
                return False
            log(tag, f'ch{key}: preparing KUMO input (attempt {attempt})')
            rc = run_to_log([sys.executable, '-u', str(Path(__file__).parent / 'prepare_comic.py'), '--series', SERIES.id, '--chapter', key],
                            BASE_ENV, work / 'prepare.log', tag)
            if rc == 0 and prepared_ok(key):
                meta = read_json(kd / 'prepare.json', {}) or {}
                log(tag, f'ch{key}: prepared {meta.get("pages")} page(s) / {meta.get("bubbles")} bubble(s) [{meta.get("mode")}]')
                return True
            log(tag, f'ch{key}: prepare failed rc={rc}')
            for ln in tail_lines(work / 'prepare.log', 4):
                log(tag, f'  | {ln[:180]}')
            time.sleep(min(60, 8 * attempt))
        write_json_atomic(kd / 'prepare_failed.json', {'at': now_iso()})
        mark_blocked(key, 'prepare', {'error': 'prepare failed'})
        return False
    return True


def extractor_loop():
    tag = 'E'
    prefetch = int(ENV.get('KUMO_PREFETCH_AHEAD', SERIES.extraction.get('prefetch_ahead', 6)))
    while not STOP.is_set():
        try:
            with SCHED_LOCK:
                pub = set(PUBLISHED)
            frontier_idx = next((i for i, k in enumerate(CHAPTERS) if k not in pub), len(CHAPTERS))
            if frontier_idx >= len(CHAPTERS):
                time.sleep(2)
                continue
            cand = None
            for idx in range(frontier_idx, min(len(CHAPTERS), frontier_idx + max(1, prefetch))):
                key = CHAPTERS[idx]
                if key in pub:
                    continue
                kd = PATHS.kumo(key)
                if translate_done(key) or (kd / 'qa_blocked.json').exists() or (kd / 'prepare_failed.json').exists():
                    continue
                if SERIES.kind == 'novel':
                    if not prepared_ok(key):
                        cand = key
                        break
                else:
                    if not extract_ok(key) or not prepared_ok(key):
                        cand = key
                        break
            if cand is None:
                time.sleep(3)
                continue
            update_worker(tag, cand, 'extract')
            ok = extract_and_prepare(cand, tag)
            if ok:
                log(tag, f'ch{cand}: extraction + prepare ready')
        except Exception as e:  # noqa: BLE001
            log(tag, f'extractor error: {e}')
            traceback.print_exc()
            time.sleep(5)
        finally:
            update_worker(tag, None, 'idle')


# --------------------------------------------------------------------------- QA
def run_comic_qa(key: str, env: dict, tag: str) -> dict:
    kd = PATHS.kumo(key)
    out = PATHS.out(key)
    p = subprocess.run(
        [str(BIN), '--lang', 'en', 'qa', str(out), '--glossary', str(SERIES.glossary), '--json'],
        env=env, cwd=str(PATHS.base), capture_output=True, text=True, timeout=240,
    )
    try:
        report = json.loads(p.stdout)
    except Exception as e:  # noqa: BLE001
        raise RuntimeError(f'QA JSON parse failed: {e}: {p.stdout[:200]}')
    write_json_atomic(kd / 'qa.json', report)
    counts = report.get('by_kind', {}) or {}
    log(tag, f'ch{key}: QA — {report.get("pages")} page(s), {report.get("bubbles")} bubble(s), '
             f'{report.get("issues")} issue(s) {counts if counts else ""}')
    if report.get('issues'):
        for d in (report.get('details') or [])[:20]:
            log(tag, f'  QA {d.get("issue_kind")} {d.get("file")}#{d.get("index")}: {d.get("detail")}')
        blocking = {k: v for k, v in counts.items() if k != 'duplicate'}
        if blocking:
            write_json_atomic(kd / 'qa_blocked.json', {'chapter': key, 'issues': counts, 'details': report.get('details', [])[:30]})
            mark_blocked(key, 'qa', {'issues': counts, 'details': report.get('details', [])[:10]})
            raise RuntimeError(f'ch{key}: blocked on QA issues {counts}')
        write_json_atomic(kd / 'qa_duplicate_warnings.json', {'chapter': key, 'issues': counts, 'details': report.get('details', [])[:30]})
        log(tag, f'ch{key}: QA duplicate warning tolerated ({counts})')
    return report


def find_kumo_pdf(out: Path, key: str, stem_hint: str | None = None) -> Path | None:
    cands = sorted(out.glob('*-fa.pdf'))
    if not cands:
        cands = sorted(out.glob('*.pdf'))
    if stem_hint:
        for c in cands:
            if c.name.startswith(stem_hint):
                return c
    return cands[0] if cands else None


# --------------------------------------------------------------------------- translation
def claim_translate(wid: str) -> str | None:
    with SCHED_LOCK:
        blocked = set(BLOCKED)
        for key in CHAPTERS:
            if key in PUBLISHED or key in CLAIMS or key in blocked:
                continue
            kd = PATHS.kumo(key)
            if translate_done(key) or (kd / 'qa_blocked.json').exists() or (kd / 'prepare_failed.json').exists() or (kd / 'extract_failed.json').exists():
                continue
            if not prepared_ok(key):
                continue
            if delegated_key(SERIES, key):
                continue
            if SERIES.kind == 'comic' and not extract_ok(key):
                continue
            CLAIMS[key] = wid
            return key
    return None


def release_claim(key: str):
    with SCHED_LOCK:
        CLAIMS.pop(key, None)


def translate_worker(wid: int):
    tag = f'T{wid}'
    home = PATHS.data / f'kumo-w{wid}'
    ensure_worker_home(home, reset=True)
    env = kumo_env(home)
    while not STOP.is_set():
        key = claim_translate(tag)
        if key is None:
            time.sleep(2)
            continue
        try:
            kd = PATHS.kumo(key)
            inp = PATHS.inp(key)
            out = PATHS.out(key)
            update_worker(tag, key, 'translate')
            sync_worker_tm(home)
            if (kd / 'translate.done').exists():
                continue
            log(tag, f'ch{key}: translating ({SERIES.kind}, quality {QUALITY})')
            if SERIES.kind == 'novel':
                # KUMO novel translates + typesets in one resumable command
                for attempt in range(1, 7):
                    if STOP.is_set():
                        return
                    pm = read_json(kd / 'prepare.json', {}) or {}
                    novel_in = inp / str(pm.get('input') or 'chapter.txt')
                    cmd = [str(BIN), '--lang', 'en', 'novel', str(novel_in), '-o', str(out),
                           '--formats', 'pdf', '--quality', QUALITY, '--glossary', str(SERIES.glossary),
                           '--series', SERIES.series_name, '--title', f'{SERIES.title_en} — Chapter {key}',
                           '--bible', str(SERIES.bible)] + (['--mock'] if MOCK else [])
                    rc = run_to_log(cmd, env, kd / 'translate.log', tag)
                    pdf = find_kumo_pdf(out, key, 'chapter')
                    if rc == 0 and pdf and pdf.stat().st_size > 10_000:
                        final = final_pdf(key)
                        final.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copy2(pdf, final)
                        rep = read_json(out / 'novel-report.json', {}) or {}
                        info = {'at': now_iso(), 'kind': 'novel', 'pdf': str(final), 'size': final.stat().st_size,
                                'duration_secs': rep.get('duration_secs'), 'quality_mode': QUALITY, 'qa_remaining': 0}
                        write_json_atomic(kd / 'translate.done', info)
                        write_json_atomic(kd / 'render.done', info)
                        merge_worker_tm(home, tag)
                        log(tag, f'ch{key}: novel translated + typeset ({final.stat().st_size} bytes)')
                        break
                    log(tag, f'ch{key}: novel attempt {attempt} failed rc={rc}')
                    for ln in tail_lines(kd / 'translate.log', 5):
                        log(tag, f'  | {ln[:180]}')
                    time.sleep(min(120, 15 * attempt))
                    if attempt == 6:
                        mark_blocked(key, 'translate', {'error': 'novel translation failed'})
                        return
                continue
            cmd = [str(BIN), '--lang', 'en', 'translate', str(inp), '-o', str(out),
                   '--quality', QUALITY, '--formats', 'pdf', '--translate-only',
                   '--glossary', str(SERIES.glossary), '--bible', str(bible_for(key)),
                   '--series', SERIES.series_name] + (['--mock'] if MOCK else [])
            rep_p = out / 'kumo-report.json'
            ok = False
            for attempt in range(1, 7):
                if STOP.is_set():
                    return
                log(tag, f'ch{key}: KUMO ultra translate-only (attempt {attempt})')
                rc = run_to_log(cmd, env, kd / 'translate.log', tag)
                if rc == 0 and rep_p.exists():
                    ok = True
                    break
                log(tag, f'ch{key}: translate attempt {attempt} failed rc={rc}')
                for ln in tail_lines(kd / 'translate.log', 6):
                    log(tag, f'  | {ln[:180]}')
                time.sleep(min(120, 15 * attempt))
            if not ok:
                mark_blocked(key, 'translate', {'error': 'translate failed permanently'})
                return
            rep = read_json(rep_p, {}) or {}
            meta = read_json(kd / 'prepare.json', {}) or {}
            log(tag, f'ch{key}: translate done — {rep.get("bubbles")} bubbles, {rep.get("translated")} AI lines, '
                     f'{rep.get("tm_hits")} TM hits, quality {rep.get("quality_mode")}, QA left {rep.get("qa_remaining")}')
            if int(rep.get('bubbles') or 0) != int(meta.get('bubbles') or -1):
                log(tag, f'ch{key}: WARNING bubble count mismatch prepare={meta.get("bubbles")} report={rep.get("bubbles")}')
            update_worker(tag, key, 'qa')
            qa = run_comic_qa(key, env, tag)
            if STOP.is_set():
                return
            merge_worker_tm(home, tag)
            info = {**{k: rep.get(k) for k in ('pages', 'bubbles', 'translated', 'tm_hits', 'min_font',
                                               'shortened', 'quality_mode', 'qa_remaining', 'duration_secs')},
                    'at': now_iso(), 'qa_issues': qa.get('issues')}
            write_json_atomic(kd / 'translate.done', info)
            log(tag, f'ch{key}: translated + QA clean, queued for render')
        except Exception as e:  # noqa: BLE001
            if not STOP.is_set():
                log(tag, f'ch{key}: worker error: {e}')
                traceback.print_exc()
                time.sleep(12)
        finally:
            release_claim(key)
            update_worker(tag, None, 'idle')


# --------------------------------------------------------------------------- rendering
def append_endpage(final: Path):
    import fitz  # PyMuPDF
    doc = fitz.open(str(final))
    page = doc.new_page(width=540, height=960)
    endpage = PATHS.base / 'assets' / 'endpage.png'
    if endpage.exists():
        page.insert_image(page.rect, filename=str(endpage), overlay=True)
    else:
        page.draw_rect(page.rect, fill=(0.05, 0.05, 0.08))
    tmp = final.with_suffix('.end.pdf')
    doc.save(str(tmp), garbage=3, deflate=True)
    doc.close()
    os.replace(tmp, final)


RENDER_CLAIM_TTL = 2700


def _render_claims_dir() -> Path:
    return PATHS.work / 'render_claims'


def _render_claim_marker(key: str) -> Path:
    return _render_claims_dir() / f'ch{key}'


def cleanup_stale_render_claims():
    """Remove claim markers owned by a previous (dead) local runner process."""
    cdir = _render_claims_dir()
    cdir.mkdir(parents=True, exist_ok=True)
    for d in cdir.glob('ch*'):
        try:
            owner = (d / 'owner').read_text().strip()
        except Exception:  # noqa: BLE001
            owner = ''
        if owner == 'runner':
            shutil.rmtree(d, ignore_errors=True)


def _try_acquire_render_marker(key: str) -> bool:
    cdir = _render_claim_marker(key)
    try:
        cdir.parent.mkdir(parents=True, exist_ok=True)
    except Exception:  # noqa: BLE001
        pass
    for _ in range(2):
        try:
            os.mkdir(cdir)
            (cdir / 'owner').write_text('runner')
            return True
        except FileExistsError:
            try:
                owner = (cdir / 'owner').read_text().strip()
            except Exception:  # noqa: BLE001
                owner = ''
            try:
                age = time.time() - cdir.stat().st_mtime
            except Exception:  # noqa: BLE001
                continue
            # owner=runner can only be a stale marker from a previous process (live local
            # claims are tracked in RENDER_CLAIMS under SCHED_LOCK; runner.lock is exclusive).
            if owner == 'runner' or age > RENDER_CLAIM_TTL or (not owner and age > 60):
                shutil.rmtree(cdir, ignore_errors=True)
                continue
            return False
        except Exception:  # noqa: BLE001
            return False
    return False


def claim_render(wid: str) -> str | None:
    with SCHED_LOCK:
        blocked = set(BLOCKED)
        pub = set(PUBLISHED)
        for key in CHAPTERS:
            if key in pub or key in blocked or key in RENDER_CLAIMS:
                continue
            kd = PATHS.kumo(key)
            if not translate_done(key) or (kd / 'qa_blocked.json').exists():
                continue
            if render_done(key) and final_pdf(key).exists():
                continue
            if not _try_acquire_render_marker(key):
                continue
            RENDER_CLAIMS.add(key)
            return key
    return None


def release_render(key: str):
    with SCHED_LOCK:
        RENDER_CLAIMS.discard(key)
        shutil.rmtree(_render_claim_marker(key), ignore_errors=True)


def renderer_worker(wid: int):
    if SERIES.kind == 'novel':
        return
    tag = f'R{wid}'
    home = PATHS.data / f'kumo-render{wid}'
    ensure_worker_home(home, reset=True)
    env = kumo_env(home)
    while not STOP.is_set():
        cand = claim_render(tag)
        if cand is None:
            time.sleep(2)
            continue
        try:
            kd = PATHS.kumo(cand)
            inp = PATHS.inp(cand)
            out = PATHS.out(cand)
            final = final_pdf(cand)
            update_worker(tag, cand, 'render')
            if render_done(cand) and final.exists():
                continue
            cmd = [str(BIN), '--lang', 'en', 'translate', str(inp), '-o', str(out),
                   '--quality', QUALITY, '--formats', 'pdf',
                   '--glossary', str(SERIES.glossary), '--bible', str(bible_for(cand)),
                   '--series', SERIES.series_name] + (['--mock'] if MOCK else [])
            ok = False
            for attempt in range(1, 5):
                if STOP.is_set():
                    return
                log(tag, f'ch{cand}: KUMO render from cache (attempt {attempt})')
                rc = run_to_log(cmd, env, kd / 'render.log', tag)
                src_pdf = out / f'chapter-{cand}-fa.pdf'
                if rc == 0 and src_pdf.exists() and src_pdf.stat().st_size > 50_000:
                    ok = True
                    break
                log(tag, f'ch{cand}: render attempt {attempt} failed rc={rc}')
                for ln in tail_lines(kd / 'render.log', 5):
                    log(tag, f'  | {ln[:180]}')
                time.sleep(10 * attempt)
            if not ok:
                mark_blocked(cand, 'render', {'error': 'render failed permanently'})
                return
            rep = read_json(out / 'kumo-report.json', {}) or {}
            min_font = float(rep.get('min_font') or 0.0)
            qa_rem = int(rep.get('qa_remaining') or 0)
            qa_ext = read_json(kd / 'qa.json', {}) or {}
            counts = qa_ext.get('by_kind', {}) or {}
            blocking_qa = {k: v for k, v in counts.items() if k != 'duplicate'}
            qa_bad = bool(blocking_qa) or (qa_rem > 0 and not (kd / "qa.json").exists())
            if qa_bad or min_font < MIN_FONT_FLOOR:
                meta = {'at': now_iso(), 'min_font': min_font, 'qa_remaining': qa_rem,
                        'qa_blocking': blocking_qa, 'shortened': rep.get('shortened'), 'bubbles': rep.get('bubbles')}
                write_json_atomic(kd / 'render_blocked.json', meta)
                mark_blocked(cand, 'render', meta)
                return
            shutil.copy2(src_pdf, final)
            append_endpage(final)
            meta = {'at': now_iso(), 'pdf': str(final), 'size': final.stat().st_size, 'pages': rep.get('pages'),
                    'min_font': min_font, 'shortened': rep.get('shortened'), 'qa_remaining': qa_rem, 'bubbles': rep.get('bubbles')}
            write_json_atomic(kd / 'render.done', meta)
            log(tag, f'ch{cand}: render done — {final.name} ({final.stat().st_size} bytes, min font {min_font:.2f}px)')
        except Exception as e:  # noqa: BLE001
            if not STOP.is_set():
                log(tag, f'ch{cand}: renderer error: {e}')
                traceback.print_exc()
                time.sleep(10)
        finally:
            release_render(cand)
            update_worker(tag, None, 'idle')


# --------------------------------------------------------------------------- publisher
def publisher_loop():
    pubscript = Path(__file__).parent / 'publish.py'
    while not STOP.is_set():
        with SCHED_LOCK:
            blocked = set(BLOCKED)
            pub = set(PUBLISHED)
        nxt = next((k for k in CHAPTERS if k not in pub), None)
        if nxt is None:
            log('P', 'all chapters published — pipeline finished')
            update_state(status='finished', stage='idle', current_chapter=None, published_frontier=None)
            STOP.set()
            return
        if nxt in blocked:
            time.sleep(3)
            continue
        kd = PATHS.kumo(nxt)
        pdf = final_pdf(nxt)
        ready = pdf.exists() and pdf.stat().st_size > 20_000 and render_done(nxt)
        if not ready:
            time.sleep(2)
            continue
        if NO_PUBLISH:
            log('P', f'ch{nxt}: render ready — dry-run (not publishing)')
            update_state(status='dry-run-ready', stage='render', current_chapter=nxt, published_frontier=nxt)
            STOP.set()
            return
        update_worker('P', nxt, 'publish')
        ok = False
        for attempt in range(1, 8):
            if STOP.is_set():
                return
            log('P', f'ch{nxt}: publishing (attempt {attempt})')
            p = subprocess.run(
                [sys.executable, '-u', str(pubscript), '--series', SERIES.id, '--chapter', nxt, '--pdf', str(pdf)],
                env=BASE_ENV, cwd=str(PATHS.base), capture_output=True, text=True,
            )
            for ln in (p.stdout or '').splitlines():
                log('P', f'ch{nxt}: {ln[:220]}')
            if p.returncode != 0 and p.stderr:
                for ln in p.stderr.splitlines()[-6:]:
                    log('P', f'ch{nxt}: ERR {ln[:220]}')
            if p.returncode == 0:
                ok = True
                break
            time.sleep(12)
        if not ok:
            log('P', f'ch{nxt}: publish failed permanently — stopping')
            update_state(status='error', stage='publish', current_chapter=nxt, error='publish failed')
            STOP.set()
            return
        pub_info = (read_json(PATHS.data / 'published.json', {}) or {}).get('chapters', {}).get(nxt, {})
        write_json_atomic(kd / 'publish.done', {'at': now_iso(), **pub_info})
        with SCHED_LOCK:
            PUBLISHED.add(nxt)
        rep = read_json(kd / 'translate.done', {}) or {}
        render = read_json(kd / 'render.done', {}) or {}
        with SCHED_LOCK:
            pub2 = set(PUBLISHED)
        nxt_unpub = next((k for k in CHAPTERS if k not in pub2), None)
        update_state(status='running', stage='running', current_chapter=nxt_unpub, last_chapter=nxt,
                     published_frontier=nxt_unpub, chapters_published=len(pub2), chapters_total=len(CHAPTERS),
                     last_report={k: rep.get(k) for k in ('pages', 'bubbles', 'translated', 'tm_hits', 'min_font',
                                                          'shortened', 'quality_mode', 'qa_remaining', 'duration_secs')},
                     last_render={k: render.get(k) for k in ('size', 'pages', 'min_font', 'bubbles')})
        update_worker('P', None, 'idle')
        log('P', f'ch{nxt}: CHAPTER COMPLETE')


# --------------------------------------------------------------------------- main
def parse_selection(spec: str, all_keys: list[str]) -> list[str]:
    if not spec or spec == 'all':
        return all_keys
    wanted = set()
    for part in spec.split(','):
        part = part.strip()
        if not part:
            continue
        if '-' in part and re.fullmatch(r'\d+-\d+', part):
            a, b = part.split('-', 1)
            for n in range(int(a), int(b) + 1):
                wanted.add(str(n))
        else:
            wanted.add(part)
    return [k for k in all_keys if k in wanted]


def main():
    global SERIES, PATHS, BIN, ENV, BASE_ENV, CHAPTERS, WORKERS, QUALITY, MIN_FONT_FLOOR, EXTERNAL_EXTRACT, NO_PUBLISH, MOCK, STATE, RENDER_WORKERS
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', default=os.environ.get('KUMO_SERIES'))
    ap.add_argument('--chapters', default=os.environ.get('KUMO_CHAPTERS', 'all'), help='all | 1-259 | 1,2,175.10')
    ap.add_argument('--workers', type=int, default=int(os.environ.get('KUMO_TRANSLATE_WORKERS', '0')) or 0)
    ap.add_argument('--quality', default=None)
    ap.add_argument('--external-extract', action='store_true', default=os.environ.get('KUMO_EXTERNAL_EXTRACT', '') == '1')
    ap.add_argument('--reset-state', action='store_true')
    ap.add_argument('--no-publish', action='store_true', help='stage/dry-run: stop when a rendered chapter is ready instead of publishing')
    ap.add_argument('--mock', action='store_true', help='offline mock translation (testing only)')
    args = ap.parse_args()
    if not args.series:
        raise SystemExit('--series is required')
    SERIES = load_series(args.series)
    PATHS = Paths(SERIES)
    BIN = PATHS.base / 'bin' / 'kumo'
    if not BIN.exists():
        raise SystemExit(f'KUMO binary missing: {BIN}')
    ENV = load_env(PATHS.base)
    BASE_ENV = {**os.environ, **ENV, 'KUMO_BASE': str(PATHS.base), 'PYTHONUNBUFFERED': '1'}
    WORKERS = args.workers or int(SERIES.translation.get('workers', 6))
    RENDER_WORKERS = max(1, int(os.environ.get('KUMO_RENDER_WORKERS') or SERIES.translation.get('render_workers', 2)))
    QUALITY = args.quality or str(SERIES.translation.get('quality', 'ultra'))
    MIN_FONT_FLOOR = float(SERIES.translation.get('min_font_floor', 9.0))
    EXTERNAL_EXTRACT = bool(args.external_extract)
    NO_PUBLISH = bool(args.no_publish)
    MOCK = bool(args.mock)

    PATHS.data.mkdir(parents=True, exist_ok=True)
    PATHS.work.mkdir(parents=True, exist_ok=True)
    PATHS.mytrans.mkdir(parents=True, exist_ok=True)
    cleanup_stale_render_claims()
    lock_f = open(PATHS.work / 'runner.lock', 'w')
    try:
        fcntl.flock(lock_f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log('P', 'another runner for this series is active — exiting')
        return
    ensure_master_home(reset=False)

    # chapter list (ordered as KURU returns, reversed to reading order)
    cache = PATHS.data / 'chapters.json'
    chapters = None
    try:
        chapters = series_chapter_list(SERIES, ENV)
        write_json_atomic(cache, {'series': SERIES.id, 'at': now_iso(), 'chapters': chapters})
    except Exception as e:  # noqa: BLE001
        log('P', f'KURU chapter list fetch failed ({e}); using cached list if available')
        chapters = (read_json(cache, {}) or {}).get('chapters')
    if not chapters:
        raise SystemExit('no chapters available (KURU fetch + cache both failed)')
    all_keys = [c['key'] for c in chapters]
    CHAPTERS = parse_selection(args.chapters, all_keys)

    STATE = read_json(PATHS.state, {}) or {}
    if args.reset_state:
        STATE = {}
    # seed published chapters from index + publish.done markers
    idx = read_json(PATHS.index, {}) or {}
    s = next((x for x in idx.get('series', []) if x.get('id') == SERIES.id), None)
    pub = set()
    for c in (s or {}).get('chapters', []):
        if c.get('db_message_id'):
            pub.add(str(c.get('chapter_key', c.get('number'))))
    for k in CHAPTERS:
        if (PATHS.kumo(k) / 'publish.done').exists():
            pub.add(k)
    PUBLISHED.update(pub & set(CHAPTERS))

    with STATE_LOCK:
        STATE.clear()
        STATE.update({
            'service': 'runner', 'series': SERIES.id, 'kind': SERIES.kind, 'pid': os.getpid(),
            'started_at': now_iso(), 'status': 'running', 'stage': 'starting',
            'chapters_total': len(CHAPTERS), 'chapters_published': len(PUBLISHED),
            'published_frontier': next((k for k in CHAPTERS if k not in PUBLISHED), None),
            'workers_count': WORKERS, 'quality': QUALITY,
            'external_extract': EXTERNAL_EXTRACT, 'memory_cap_note': 'main host 700M / helper A 950M',
            'workers': {}, 'updated_at': now_iso(),
        })
        write_json_atomic(PATHS.state, STATE)
    log('P', f'KUMO runner start — series={SERIES.id} ({SERIES.kind}/{SERIES.type}), chapters={len(CHAPTERS)}, '
             f'published={len(PUBLISHED)}, next={STATE["published_frontier"]}, workers={WORKERS}, quality={QUALITY}, '
             f'external_extract={EXTERNAL_EXTRACT}')

    threads = []
    if not EXTERNAL_EXTRACT:
        threads.append(threading.Thread(target=extractor_loop, name='E', daemon=True))
    for i in range(1, WORKERS + 1):
        threads.append(threading.Thread(target=translate_worker, args=(i,), name=f'T{i}', daemon=True))
    if SERIES.kind == 'comic':
        for i in range(1, RENDER_WORKERS + 1):
            threads.append(threading.Thread(target=renderer_worker, args=(i,), name=f'R{i}', daemon=True))
    for t in threads:
        t.start()
    try:
        publisher_loop()
    except KeyboardInterrupt:
        log('P', 'interrupted — shutting down')
    finally:
        STOP.set()
        for t in threads:
            t.join(timeout=5)


if __name__ == '__main__':
    main()
