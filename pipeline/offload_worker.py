#!/usr/bin/env python3
"""Bounded offload worker: extract + prepare comic chapters on a helper server (e.g. app-01).

Runs outside the main pipeline host; results are pulled by pipeline/app01_pull.py into the
main host's per-series work tree. Designed to run under a strict systemd cgroup RAM cap.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import fcntl
import os
import re
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (Kuru, Paths, chapter_list_ordered, load_env, load_series, log, now_iso,
                    read_json, write_json_atomic)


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
    args = ap.parse_args()
    series = load_series(args.series)
    if series.kind != 'comic':
        raise SystemExit('offload worker currently supports comic-kind series')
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
        chapters = chapter_list_ordered(kuru.chapters(series.source, series.source_id))
        write_json_atomic(cache, {'series': series.id, 'at': now_iso(), 'chapters': chapters})
    except Exception as e:  # noqa: BLE001
        log('W', f'chapter list fetch failed ({e}); using cache')
        chapters = (read_json(cache, {}) or {}).get('chapters') or []
    if not chapters:
        raise SystemExit('no chapters for offload worker')
    all_keys = [c['key'] for c in chapters]
    targets = parse_selection(args.chapters, all_keys)
    queue = [k for k in targets if not (done_dir / f'ch{k}.ok').exists()]
    idx = [0]
    qlock = threading.Lock()
    log('W', f'offload start — series={series.id}, targets={len(targets)}, pending={len(queue)}, '
             f'chapter_workers={args.workers}, page_concurrency={args.page_concurrency}')

    def run_chapter(key: str) -> bool:
        work = paths.ch(key)
        kd = paths.kumo(key)
        work.mkdir(parents=True, exist_ok=True)
        kd.mkdir(parents=True, exist_ok=True)
        envp = {**os.environ, 'KUMO_BASE': str(paths.base), 'PYTHONUNBUFFERED': '1',
                'KUMO_EXTRACT_CONCURRENCY': str(args.page_concurrency)}
        logp = work / 'offload.log'
        with open(logp, 'a', encoding='utf-8') as lf:
            lf.write(f'\n=== offload {now_iso()} ===\n')
            lf.flush()
            if not ((work / 'extract.ok').exists() and (work / 'extract.json').exists()):
                log('W', f'ch{key}: extracting')
                rc = subprocess.run([sys.executable, '-u', str(Path(__file__).parent / 'extract_comic.py'),
                                     '--series', series.id, '--chapter', key],
                                    env=envp, cwd=str(paths.base), stdout=lf, stderr=subprocess.STDOUT).returncode
                if rc != 0 or not (work / 'extract.json').exists():
                    log('W', f'ch{key}: extract failed rc={rc}')
                    return False
            log('W', f'ch{key}: preparing')
            rc = subprocess.run([sys.executable, '-u', str(Path(__file__).parent / 'prepare_comic.py'),
                                 '--series', series.id, '--chapter', key, '--force'],
                                env=envp, cwd=str(paths.base), stdout=lf, stderr=subprocess.STDOUT).returncode
            meta = read_json(kd / 'prepare.json', {}) or {}
            imgs = meta.get('images') or []
            if rc != 0 or not imgs or len(imgs) != int(meta.get('pages') or 0):
                log('W', f'ch{key}: prepare failed rc={rc}')
                return False
            marker = done_dir / f'ch{key}.ok'
            write_json_atomic(marker, {'chapter': key, 'at': now_iso(), 'pages': meta.get('pages'),
                                       'bubbles': meta.get('bubbles'), 'mode': meta.get('mode')})
            log('W', f'ch{key}: DONE pages={meta.get("pages")} bubbles={meta.get("bubbles")} mode={meta.get("mode")}')
            return True

    def worker(wid: int):
        while True:
            with qlock:
                if idx[0] >= len(queue):
                    return
                key = queue[idx[0]]
                idx[0] += 1
            if (done_dir / f'ch{key}.ok').exists():
                continue
            for attempt in range(1, 3):
                try:
                    if run_chapter(key):
                        break
                except Exception as e:  # noqa: BLE001
                    log('W', f'ch{key}: error {e}')
                time.sleep(10 if attempt == 1 else 0)
            else:
                log('W', f'ch{key}: FAILED permanently')

    threads = [threading.Thread(target=worker, args=(i + 1,), name=f'W{i + 1}', daemon=True) for i in range(args.workers)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    log('W', 'offload worker finished')


if __name__ == '__main__':
    main()
