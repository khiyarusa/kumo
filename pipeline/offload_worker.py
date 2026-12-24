#!/usr/bin/env python3
"""Bounded offload worker: extract + prepare comic chapters on a helper server (e.g. helper A or helper).

Runs outside the main pipeline host; results are pulled by pipeline/pull_worker.py into the
main host's per-series work tree. Designed to run under a strict systemd cgroup RAM cap.

With `--push-main` (used on a helper host) the worker pushes each prepared chapter directly to
main host via SSH/tar (pipeline/helper_sync.py) and cleans up local copies; `--reverse`
walks chapters from the end of the series so two helpers can meet in the middle.
"""
from __future__ import annotations

import argparse
import fcntl
import os
import re
import shutil
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (Kuru, Paths, chapter_list_ordered, load_env, load_series, log, now_iso,
                    read_json, series_chapter_list, write_json_atomic)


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
            wanted.update(str(n) for n in range(int(a), int(b) + 1))
        else:
            wanted.add(part)
    return [k for k in all_keys if k in wanted]


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--chapters', default='all')
    ap.add_argument('--workers', type=int, default=int(os.environ.get('OFFLOAD_CHAPTER_WORKERS', '2')))
    ap.add_argument('--page-concurrency', type=int, default=int(os.environ.get('OFFLOAD_PAGE_CONCURRENCY', '2')))
    ap.add_argument('--reverse', action='store_true', help='process chapters from the end of the series')
    ap.add_argument('--push-main', action='store_true',
                    help='push prepared chapters directly to main host and clean up local copies')
    ap.add_argument('--keep-local', action='store_true', help='keep pushed chapter dirs on this host')
    args = ap.parse_args()
    series = load_series(args.series)
    if series.kind != 'comic':
        raise SystemExit('offload worker currently supports comic-kind series')
    helper_sync = None
    if args.push_main:
        import helper_sync as _ms
        helper_sync = _ms
    paths = Paths(series)
    work_root = paths.work
    done_dir = work_root / 'done'
    done_dir.mkdir(parents=True, exist_ok=True)
    paths.mytrans.mkdir(parents=True, exist_ok=True)
    env = load_env(series.base)
    lock_f = open(work_root / 'offload.lock', 'w')
    try:
        fcntl.flock(lock_f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log('W', 'another offload worker is active — exiting')
        return
    cache = paths.data / 'chapters.json'
    try:
        kuru = Kuru(env)
        chapters = series_chapter_list(series, env)
        write_json_atomic(cache, {'series': series.id, 'at': now_iso(), 'chapters': chapters})
    except Exception as e:  # noqa: BLE001
        log('W', f'chapter list fetch failed ({e}); using cache')
        chapters = (read_json(cache, {}) or {}).get('chapters') or []
    if not chapters:
        raise SystemExit('no chapters for offload worker')
    all_keys = [c['key'] for c in chapters]
    targets = parse_selection(args.chapters, all_keys)
    if args.reverse:
        targets = list(reversed(targets))
    remote_existing: set[str] = set()
    if helper_sync is not None:
        remote_existing = helper_sync.remote_existing_keys(series.id)
        targets = [k for k in targets if k not in remote_existing]
    queue = [k for k in targets
             if not (done_dir / f'ch{k}.ok').exists() and k not in remote_existing]
    idx = [0]
    qlock = threading.Lock()
    log('W', f'offload start — series={series.id}, targets={len(targets)}, pending={len(queue)}, '
             f'chapter_workers={args.workers}, page_concurrency={args.page_concurrency}, '
             f'reverse={args.reverse}, push_main={args.push_main}, already_remote={len(remote_existing)}')

    def run_chapter(key: str) -> dict | None:
        work = paths.ch(key)
        kd = paths.kumo(key)
        work.mkdir(parents=True, exist_ok=True)
        kd.mkdir(parents=True, exist_ok=True)
        envp = {**os.environ, 'KUMO_BASE': str(paths.base), 'PYTHONUNBUFFERED': '1',
                'KUMO_EXTRACT_CONCURRENCY': str(args.page_concurrency),
                'KUMO_OCR_CONCURRENCY': str(args.page_concurrency)}
        logp = work / 'offload.log'
        with open(logp, 'a', encoding='utf-8') as lf:
            lf.write(f'\n=== offload {now_iso()} ===\n')
            lf.flush()
            if helper_sync is not None and helper_sync.remote_chapter_exists(series.id, key):
                log('W', f'ch{key}: already on main host — skip')
                return {'skipped': True, 'chapter': key}
            if not ((work / 'extract.ok').exists() and (work / 'extract.json').exists()):
                log('W', f'ch{key}: extracting')
                rc = subprocess.run([sys.executable, '-u', str(Path(__file__).parent / 'extract_comic.py'),
                                     '--series', series.id, '--chapter', key],
                                    env=envp, cwd=str(paths.base), stdout=lf, stderr=subprocess.STDOUT).returncode
                if rc != 0 or not (work / 'extract.json').exists():
                    log('W', f'ch{key}: extract failed rc={rc}')
                    return None
            log('W', f'ch{key}: preparing')
            rc = subprocess.run([sys.executable, '-u', str(Path(__file__).parent / 'prepare_comic.py'),
                                 '--series', series.id, '--chapter', key, '--force'],
                                env=envp, cwd=str(paths.base), stdout=lf, stderr=subprocess.STDOUT).returncode
            meta = read_json(kd / 'prepare.json', {}) or {}
            imgs = meta.get('images') or []
            if rc != 0 or not imgs or len(imgs) != int(meta.get('pages') or 0):
                log('W', f'ch{key}: prepare failed rc={rc}')
                return None
            return {'chapter': key, 'at': now_iso(), 'pages': meta.get('pages'),
                    'bubbles': meta.get('bubbles'), 'mode': meta.get('mode')}

    def finish_chapter(key: str, meta: dict, ok: bool):
        if not ok:
            return
        if helper_sync is not None:
            if not meta.get('skipped'):
                pushed = False
                for attempt in range(1, 4):
                    try:
                        if helper_sync.push_extracted(series.id, key, paths.mytrans):
                            pushed = True
                            break
                    except Exception as e:  # noqa: BLE001
                        log('W', f'ch{key}: push error {e}')
                    time.sleep(5 * attempt)
                if not pushed:
                    log('W', f'ch{key}: PUSH FAILED — leaving local copy for retry')
                    return
                log('W', f'ch{key}: PUSHED to main host ({meta.get("pages")} pages / {meta.get("bubbles")} bubbles)')
                if not args.keep_local:
                    shutil.rmtree(paths.ch(key), ignore_errors=True)
        marker = done_dir / f'ch{key}.ok'
        write_json_atomic(marker, {**meta, 'pushed': bool(helper_sync is not None)})
        log('W', f'ch{key}: DONE pages={meta.get("pages")} bubbles={meta.get("bubbles")} mode={meta.get("mode")}')

    max_done = int(os.environ.get('OFFLOAD_MAX_DONE', '40'))

    def worker(wid: int):
        while True:
            while True:
                with qlock:
                    if idx[0] >= len(queue):
                        return
                if len(list(done_dir.glob('ch*.ok'))) < max_done:
                    break
                time.sleep(15)
            with qlock:
                if idx[0] >= len(queue):
                    return
                key = queue[idx[0]]
                idx[0] += 1
            if (done_dir / f'ch{key}.ok').exists():
                continue
            success = False
            for attempt in range(1, 3):
                try:
                    meta = run_chapter(key)
                    if meta is not None:
                        finish_chapter(key, meta, True)
                        success = True
                        break
                except Exception as e:  # noqa: BLE001
                    log('W', f'ch{key}: error {e}')
                time.sleep(10 if attempt == 1 else 0)
            if not success and not (done_dir / f'ch{key}.ok').exists():
                # Retry the failed chapter before moving far ahead: publishing is sequential, so a
                # missing frontier chapter would otherwise stall the whole queue when the helper's
                # done-marker cap fills up with later chapters.
                log('W', f'ch{key}: failed — will retry after cooldown')
                with qlock:
                    queue.insert(min(idx[0], len(queue)), key)
                time.sleep(20)

    threads = [threading.Thread(target=worker, args=(i + 1,), name=f'W{i + 1}', daemon=True) for i in range(args.workers)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    log('W', 'offload worker finished')


if __name__ == '__main__':
    main()
