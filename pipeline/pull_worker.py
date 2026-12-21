#!/usr/bin/env python3
"""Puller: copy prepared chapters produced by an offload helper worker into the
main pipeline's per-series work tree, atomically and only when complete."""
from __future__ import annotations

import argparse
import fcntl
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import Paths, load_series, log, now_iso


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--host', default=os.environ.get('KUMO_OFFLOAD_HOST', ''))
    ap.add_argument('--key', default=os.path.expanduser(os.environ.get('KUMO_OFFLOAD_KEY', '~/.ssh/kumo_offload')))
    ap.add_argument('--remote-base', default=os.environ.get('KUMO_OFFLOAD_BASE', '/srv/kumo-offload'))
    ap.add_argument('--interval', type=int, default=4)
    args = ap.parse_args()
    if not args.host:
        raise SystemExit('--host or KUMO_OFFLOAD_HOST is required (SSH target of the offload helper)')
    series = load_series(args.series)
    paths = Paths(series)
    local_my = paths.mytrans
    incoming = local_my / '.incoming'
    local_my.mkdir(parents=True, exist_ok=True)
    lock = open(paths.work / 'pull.lock', 'w')
    paths.work.mkdir(parents=True, exist_ok=True)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log('pull', 'another puller is active — exiting')
        return
    ssh = ['ssh', '-i', args.key, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=accept-new',
           '-o', 'ConnectTimeout=12', '-o', 'ServerAliveInterval=15', args.host]
    rem_my = f'{args.remote_base}/work/{series.id}/mytrans'
    rem_done = f'{args.remote_base}/work/{series.id}/done'
    log('pull', f'started series={series.id} watching {args.host}:{rem_done}')

    def list_done() -> list[str]:
        try:
            p = subprocess.run(ssh + [f'ls -1 {rem_done} 2>/dev/null || true'], capture_output=True, text=True, timeout=30)
            if p.returncode != 0:
                return []
            return sorted(m.group(1) for line in p.stdout.splitlines() if (m := re.fullmatch(r'ch(.+)\.ok', line.strip())))
        except Exception as e:  # noqa: BLE001
            log('pull', f'list error: {e}')
            return []

    def consume_remote(key: str):
        # Delete the helper's prepared chapter + done marker after a validated import so helper
        # disks stay bounded during long series.
        try:
            cmd = f'rm -rf {rem_my}/ch{key} {rem_done}/ch{key}.ok'
            p = subprocess.run(ssh + [cmd], capture_output=True, text=True, timeout=40)
            if p.returncode != 0:
                log('pull', f'ch{key}: remote cleanup failed rc={p.returncode}')
        except Exception as e:  # noqa: BLE001
            log('pull', f'ch{key}: remote cleanup error: {e}')

    def pull_chapter(key: str):
        local = paths.ch(key)
        if local.exists():
            if (local / 'extract.ok').exists() and (local / 'kumo' / 'prepare.ok').exists():
                consume_remote(key)
            return False
        incoming.mkdir(parents=True, exist_ok=True)
        stage = incoming / f'ch{key}'
        if stage.exists():
            shutil.rmtree(stage, ignore_errors=True)
        # exclude raw source downloads; KUMO input/prepare markers are all the main host needs
        cmd = ssh + [f'tar -C {rem_my} --exclude="ch{key}/raw" -cf - "ch{key}"']
        p1 = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        p2 = subprocess.Popen(['tar', '-C', str(incoming), '-xf', '-'], stdin=p1.stdout,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        p1.stdout.close()
        _, err2 = p2.communicate(timeout=300)
        _, err1 = p1.communicate(timeout=30)
        if p1.returncode != 0 or p2.returncode != 0:
            log('pull', f'ch{key}: fetch failed rc={p1.returncode}/{p2.returncode} {err1[-120:]!r} {err2[-120:]!r}')
            shutil.rmtree(stage, ignore_errors=True)
            return False
        try:
            if not (stage / 'extract.ok').exists() or not (stage / 'extract.json').exists():
                raise RuntimeError('missing extract markers')
            if not (stage / 'kumo' / 'prepare.ok').exists() or not (stage / 'kumo' / 'prepare.json').exists():
                raise RuntimeError('missing prepare markers')
            meta = json.loads((stage / 'kumo' / 'prepare.json').read_text())
            inp = stage / 'kumo' / f'chapter-{key}'
            imgs = sorted(f.name for f in inp.iterdir() if f.suffix.lower() in ('.webp', '.jpg', '.jpeg', '.png'))
            pages = int(meta.get('pages') or 0)
            if not pages or len(imgs) != pages or len(meta.get('images') or []) != pages:
                raise RuntimeError(f'validation pages={pages} imgs={len(imgs)} meta={len(meta.get("images") or [])}')
        except Exception as e:  # noqa: BLE001
            log('pull', f'ch{key}: staged validation failed: {e}')
            shutil.rmtree(stage, ignore_errors=True)
            return False
        if local.exists():
            shutil.rmtree(stage, ignore_errors=True)
            return False
        try:
            os.rename(stage, local)
        except OSError as e:
            log('pull', f'ch{key}: rename failed: {e}')
            shutil.rmtree(stage, ignore_errors=True)
            return False
        log('pull', f'ch{key}: IMPORTED from offload ({meta.get("pages")} pages / {meta.get("bubbles")} bubbles)')
        consume_remote(key)
        return True

    max_backlog = int(os.environ.get('KUMO_PULL_MAX_BACKLOG', '30'))

    def local_backlog() -> int:
        try:
            return sum(1 for x in local_my.iterdir() if x.is_dir() and x.name.startswith('ch'))
        except Exception:  # noqa: BLE001
            return 0

    while True:
        try:
            for key in list_done():
                local = paths.ch(key)
                if local.exists():
                    if (local / 'extract.ok').exists() and (local / 'kumo' / 'prepare.ok').exists():
                        consume_remote(key)
                    continue
                if local_backlog() >= max_backlog:
                    break
                pull_chapter(key)
        except Exception as e:  # noqa: BLE001
            log('pull', f'loop error: {e}')
        time.sleep(args.interval)


if __name__ == '__main__':
    main()
