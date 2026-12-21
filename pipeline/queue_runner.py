#!/usr/bin/env python3
"""Automatic series queue orchestrator for main host.

Watches `pipeline/queue.json` and starts the next series' services as soon as the current one
finishes publishing every chapter (state.json status == finished). For each series it starts:

  * systemd --user unit  kumo-<series>.service        (pipeline runner)
  * systemd --user unit  kumo-<series>-pull.service   (offload helper prepared-chapter puller)
  * offload helper user unit     kumo-offload-<series>.service (ascending OCR offload worker)

The helper server follows the same queue order on its own (helper_worker.py extracts from the
end and translates odd chapters), so no inbound connection to a helper host is needed.
"""
from __future__ import annotations

import argparse
import fcntl
import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import Paths, load_series, log, now_iso, read_json, write_json_atomic

BASE = Path(os.environ.get('KUMO_BASE') or Path(__file__).resolve().parent.parent).resolve()
QUEUE_FILE = BASE / 'pipeline' / 'queue.json'
QSTATE = BASE / 'data' / 'queue.json'
OFFLOAD_SSH = os.environ.get('KUMO_HELPER_SSH', '').strip()


def load_queue() -> list[str]:
    d = json.loads(QUEUE_FILE.read_text())
    q = d.get('series') if isinstance(d, dict) else d
    return [str(x) for x in (q or []) if str(x).strip()]


def sh(cmd: list[str] | str, timeout: int = 30) -> tuple[int, str]:
    try:
        p = subprocess.run(cmd, shell=isinstance(cmd, str), capture_output=True, text=True, timeout=timeout)
        return p.returncode, (p.stdout or '') + (p.stderr or '')
    except Exception as e:  # noqa: BLE001
        return 1, str(e)


def unit_active(unit: str) -> bool:
    rc, out = sh(['systemctl', '--user', 'is-active', unit], timeout=12)
    return rc == 0 and out.strip().splitlines()[-1:] == ['active']


def series_state(sid: str) -> dict:
    return read_json(BASE / 'data' / sid / 'state.json', {}) or {}


def restart_offload(sid: str) -> bool:
    if not OFFLOAD_SSH:
        log('Q', f'{sid}: KUMO_HELPER_SSH not configured — skipping remote offload worker start')
        return False
    unit = f'kumo-offload-{sid}.service'
    cmd = (f'export XDG_RUNTIME_DIR=/run/user/$(id -u); systemctl --user restart {unit} 2>&1 || '
           f'systemctl --user start {unit} 2>&1')
    rc, out = sh(f'{OFFLOAD_SSH} {json.dumps(cmd)}', timeout=40)
    if rc != 0 or 'Failed' in out or 'not found' in out.lower():
        log('Q', f'{sid}: offload helper start failed: {out.strip()[:200]}')
        return False
    log('Q', f'{sid}: offload helper unit started ({unit})')
    return True


def stop_unit(unit: str):
    sh(['systemctl', '--user', 'stop', unit], timeout=20)


OFFLOAD_UNITS = (
    'kumo-offload.service',
    'kumo-offload-tbate.service',
    'kumo-offload-jjk.service',
    'kumo-offload-chainsaw-man.service',
    'kumo-offload-solo-leveling.service',
    'kumo-offload-ancient-sovereign.service',
)


def stop_stale_offloads(keep_unit: str) -> None:
    if not OFFLOAD_SSH:
        return
    units = ' '.join(u for u in OFFLOAD_UNITS if u != keep_unit)
    cmd = (f'export XDG_RUNTIME_DIR=/run/user/$(id -u); systemctl --user stop {units} 2>/dev/null || true')
    rc, _ = sh(f'{OFFLOAD_SSH} {json.dumps(cmd)}', timeout=40)
    if rc == 0:
        log('Q', f'offload helper: stale OCR units stopped (kept {keep_unit})')


def start_series(sid: str) -> bool:
    load_series(sid)  # raises if config missing
    work = BASE / 'work' / sid
    (work / 'mytrans').mkdir(parents=True, exist_ok=True)
    (BASE / 'data' / sid).mkdir(parents=True, exist_ok=True)
    ok = True
    for unit in (f'kumo-{sid}-pull.service', f'kumo-{sid}.service'):
        rc, out = sh(['systemctl', '--user', 'start', unit], timeout=30)
        if rc != 0:
            log('Q', f'{sid}: failed to start {unit}: {out.strip()[:200]}')
            ok = False
        else:
            log('Q', f'{sid}: started {unit}')
    stop_stale_offloads(f'kumo-offload-{sid}.service')
    restart_offload(sid)
    return ok


def save_state(st: dict):
    write_json_atomic(QSTATE, st)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--interval', type=int, default=12)
    ap.add_argument('--once', action='store_true')
    args = ap.parse_args()
    queue = load_queue()
    if not queue:
        raise SystemExit('queue is empty')
    lock = open(BASE / 'data' / 'queue.lock', 'w')
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        log('Q', 'another queue orchestrator is active — exiting')
        return
    st = read_json(QSTATE, {}) or {}
    st.setdefault('service', 'queue')
    st.setdefault('history', [])
    log('Q', f'queue orchestrator start — queue={queue} active={st.get("active")}')

    restart_marks: dict[str, list[float]] = {}
    while True:
        try:
            active = st.get('active')
            if active is None:
                nxt = None
                for sid in queue:
                    if series_state(sid).get('status') == 'finished':
                        continue
                    nxt = sid
                    break
                if nxt is None:
                    if st.get('status') != 'finished':
                        log('Q', 'all queued series finished')
                        st.update(status='finished', active=None, updated_at=now_iso())
                        save_state(st)
                else:
                    state = series_state(nxt)
                    unit = f'kumo-{nxt}.service'
                    if state.get('status') == 'running' and unit_active(unit):
                        # already running (e.g. TBATE when orchestrator starts)
                        st.update(active=nxt, status='running', started_at=state.get('started_at') or now_iso(),
                                  updated_at=now_iso())
                        save_state(st)
                        log('Q', f'watching already-running series {nxt}')
                    else:
                        log('Q', f'starting next series in queue: {nxt}')
                        start_series(nxt)
                        st.update(active=nxt, status='running', started_at=now_iso(), updated_at=now_iso())
                        save_state(st)
            else:
                sid = active
                state = series_state(sid)
                unit = f'kumo-{sid}.service'
                active_now = unit_active(unit)
                if state.get('status') == 'finished' and not active_now:
                    hist = st.setdefault('history', [])
                    hist.append({'series': sid, 'finished_at': now_iso(),
                                 'chapters_published': state.get('chapters_published')})
                    stop_unit(f'kumo-{sid}-pull.service')
                    log('Q', f'{sid}: FINISHED — stopped puller; queue advancing')
                    st.update(active=None, status='running',
                              last_finished=sid, updated_at=now_iso())
                    save_state(st)
                elif not active_now:
                    status = state.get('status')
                    if status in ('blocked', 'error'):
                        if st.get('alert') != f'{sid}:{status}':
                            log('Q', f'ALERT {sid} is {status}: {state.get("error") or state.get("blocked") or state.get("stage")}')
                            st.update(status='blocked', alert=f'{sid}:{status}', updated_at=now_iso())
                            save_state(st)
                    else:
                        # service died without a terminal state: restart a few times, then alert
                        marks = restart_marks.setdefault(sid, [])
                        now = time.time()
                        marks[:] = [t for t in marks if now - t < 900]
                        if len(marks) < 3:
                            marks.append(now)
                            log('Q', f'WARNING {sid} runner inactive while status={status} — restarting ({len(marks)}/3)')
                            rc, out = sh(['systemctl', '--user', 'start', unit], timeout=30)
                            if rc != 0:
                                log('Q', f'{sid}: restart failed: {out.strip()[:200]}')
                            time.sleep(5)
                        elif st.get('alert') != f'{sid}:dead':
                            log('Q', f'ALERT {sid} runner inactive repeatedly while status={status}')
                            st.update(status='dead', alert=f'{sid}:dead', updated_at=now_iso())
                            save_state(st)
                else:
                    if st.get('status') != 'running' or st.get('alert'):
                        st.update(status='running', alert=None, updated_at=now_iso())
                        save_state(st)
                    # keep queue state fresh with current series progress
                    frontier = state.get('published_frontier')
                    if st.get('published_frontier') != frontier or st.get('chapters_published') != state.get('chapters_published'):
                        st.update(published_frontier=frontier, chapters_published=state.get('chapters_published'),
                                  chapters_total=state.get('chapters_total'), updated_at=now_iso())
                        save_state(st)
        except Exception as e:  # noqa: BLE001
            log('Q', f'orchestrator error: {e}')
        if args.once:
            return
        time.sleep(args.interval)


if __name__ == '__main__':
    main()
