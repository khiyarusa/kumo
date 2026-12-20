#!/usr/bin/env python3
"""SSH/tar sync helpers for the Moz helper server -> catcher-proud pipeline."""
from __future__ import annotations

import io
import json
import os
import shutil
import subprocess
import tarfile
from pathlib import Path

SSH_HOST = os.environ.get('KUMO_CATCHER_HOST', 'ubuntu@3.129.86.41')
SSH_KEY = os.environ.get('KUMO_CATCHER_KEY', os.path.expanduser('~/.ssh/kumo_catcher'))
REMOTE_BASE = os.environ.get('KUMO_CATCHER_BASE', '/home/ubuntu/kumo-pipeline')
SSH = ['ssh', '-i', SSH_KEY, '-o', 'BatchMode=yes', '-o', 'StrictHostKeyChecking=accept-new',
       '-o', 'ConnectTimeout=12', '-o', 'ServerAliveInterval=15', SSH_HOST]


def remote_my(series_id: str) -> str:
    return f'{REMOTE_BASE}/work/{series_id}/mytrans'


def remote_claims(series_id: str) -> str:
    return f'{REMOTE_BASE}/work/{series_id}/moz_claims'


def remote_render_claims(series_id: str) -> str:
    return f'{REMOTE_BASE}/work/{series_id}/render_claims'


def ssh_run(cmd: str, input_bytes: bytes | None = None, timeout: int = 300) -> subprocess.CompletedProcess:
    return subprocess.run(SSH + [cmd], input=input_bytes, capture_output=True, timeout=timeout)


def make_tar(base: Path, rel_paths: list[str]) -> bytes:
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode='w') as tf:
        for rel in rel_paths:
            p = base / rel
            if p.exists():
                tf.add(p, arcname=rel, recursive=True)
    return buf.getvalue()


def remote_chapter_exists(series_id: str, key: str) -> bool:
    p = ssh_run(f'test -e "{remote_my(series_id)}/ch{key}/extract.ok" && echo Y || echo N', timeout=30)
    return p.returncode == 0 and p.stdout.decode(errors='replace').strip() == 'Y'


def remote_existing_keys(series_id: str) -> set[str]:
    """Chapter keys already extracted (extract.ok) on catcher-proud."""
    my = remote_my(series_id)
    cmd = (f'cd "{my}" 2>/dev/null || exit 0; for d in ch*; do [ -d "$d" ] || continue; '
           f'[ -f "$d/extract.ok" ] && echo "${{d#ch}}"; done')
    p = ssh_run(cmd, timeout=40)
    if p.returncode != 0:
        return set()
    return {x.strip() for x in p.stdout.decode(errors='replace').splitlines() if x.strip()}


def push_extracted(series_id: str, key: str, local_my: Path) -> bool:
    """Push a prepared comic chapter (without raw slices) atomically to the main host."""
    rel = f'ch{key}'
    paths = [f'{rel}/extract.json', f'{rel}/extract.ok', f'{rel}/kumo/prepare.json', f'{rel}/kumo/prepare.ok',
             f'{rel}/kumo/chapter-{key}']
    tar_bytes = make_tar(local_my, paths)
    my = remote_my(series_id)
    cmd = (f'set -e; mkdir -p "{my}"; cd "{my}"; stage=".incoming_moz_ch{key}"; rm -rf "$stage"; '
           f'mkdir -p "$stage"; tar -C "$stage" -xf -; '
           f'if [ ! -e "ch{key}" ]; then mv "$stage/ch{key}" "ch{key}"; echo IMPORTED; '
           f'else rm -rf "$stage"; echo EXISTS; fi; rm -rf "$stage"')
    p = ssh_run(cmd, input_bytes=tar_bytes, timeout=420)
    if p.returncode != 0:
        return False
    out = p.stdout.decode(errors='replace').strip().splitlines()
    return bool(out) and out[-1] in ('IMPORTED', 'EXISTS')


def pull_prepared(series_id: str, key: str, local_my: Path) -> bool:
    local = local_my / f'ch{key}'
    if local.exists():
        shutil.rmtree(local, ignore_errors=True)
    local_my.mkdir(parents=True, exist_ok=True)
    # drop any stale local kumo output so translation resumes from the remote state only
    cmd = SSH + [f'tar -C "{remote_my(series_id)}" --exclude="ch{key}/raw" -cf - "ch{key}"']
    p1 = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    p2 = subprocess.Popen(['tar', '-C', str(local_my), '-xf', '-'], stdin=p1.stdout,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    p1.stdout.close()
    p2.communicate(timeout=300)
    p1.communicate(timeout=30)
    return p1.returncode == 0 and p2.returncode == 0 and (local / 'kumo' / 'prepare.ok').exists()


def pull_tm(series_id: str, dest: Path) -> bool:
    """Copy the main host's master translation memory for a series into the local Moz home."""
    p = ssh_run(f'cat "{REMOTE_BASE}/data/{series_id}/kumo-home/tm.json" 2>/dev/null || true', timeout=60)
    if p.returncode != 0 or not p.stdout:
        return False
    try:
        json.loads(p.stdout.decode())
    except Exception:  # noqa: BLE001
        return False
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix('.tm.tmp')
    tmp.write_bytes(p.stdout)
    os.replace(tmp, dest)
    return True


def push_marker(series_id: str, key: str, name: str, data: dict) -> bool:
    cmd = f'set -e; mkdir -p "{remote_my(series_id)}/ch{key}/kumo"; cat > "{remote_my(series_id)}/ch{key}/kumo/{name}.tmp"; mv "{remote_my(series_id)}/ch{key}/kumo/{name}.tmp" "{remote_my(series_id)}/ch{key}/kumo/{name}"'
    p = ssh_run(cmd, input_bytes=(json.dumps(data, ensure_ascii=False) + '\n').encode(), timeout=60)
    return p.returncode == 0


def push_translated(series_id: str, key: str, local_ch: Path, final_name: str, render_meta: dict,
                    claim_dir: str | None = None) -> bool:
    rel = f'ch{key}'
    paths = [f'{rel}/{final_name}', f'{rel}/kumo/translate.done', f'{rel}/kumo/qa.json',
             f'{rel}/kumo/out/_cache/annotations']
    if (local_ch / 'kumo' / 'qa_duplicate_warnings.json').exists():
        paths.append(f'{rel}/kumo/qa_duplicate_warnings.json')
    tar_bytes = make_tar(local_ch.parent, paths)
    my = remote_my(series_id)
    cmd = f'set -e; cd "{my}"; mkdir -p "ch{key}/kumo"; tar -xf -'
    p = ssh_run(cmd, input_bytes=tar_bytes, timeout=600)
    if p.returncode != 0:
        return False
    # publish render.done last and atomically so the main publisher only sees complete output
    cdir = claim_dir or remote_claims(series_id)
    cmd2 = (f'set -e; cd "{my}/ch{key}/kumo"; cat > render.done.tmp && mv render.done.tmp render.done; '
            f'rm -rf "{cdir}/ch{key}"')
    p2 = ssh_run(cmd2, input_bytes=(json.dumps(render_meta, ensure_ascii=False) + '\n').encode(), timeout=60)
    return p2.returncode == 0


CLAIM_TTL = int(os.environ.get('KUMO_CLAIM_TTL', '2700'))


def claim(series_id: str, key: str) -> bool:
    cdir = remote_claims(series_id)
    cmd = (f'mkdir -p "{cdir}"; d="{cdir}/ch{key}"; '
           f'if [ -d "$d" ]; then age=$(( $(date +%s) - $(stat -c %Y "$d") )); '
           f'[ "$age" -gt {CLAIM_TTL} ] && rm -rf "$d" || {{ echo BUSY; exit 0; }}; fi; '
           f'mkdir "$d" 2>/dev/null && echo CLAIMED || echo BUSY')
    p = ssh_run(cmd, timeout=30)
    return p.returncode == 0 and p.stdout.decode(errors='replace').strip().endswith('CLAIMED')


def release_claim(series_id: str, key: str) -> None:
    cdir = remote_claims(series_id)
    ssh_run(f'rm -rf "{cdir}/ch{key}"', timeout=30)


def remote_candidates(series_id: str) -> list[str]:
    my = remote_my(series_id)
    cmd = (f'cd "{my}" 2>/dev/null || exit 0; for d in ch*; do '
           f'[ -d "$d" ] || continue; [ -f "$d/kumo/prepare.ok" ] || continue; '
           f'[ -f "$d/kumo/prepare_failed.json" ] && continue; '
           f'[ -f "$d/kumo/translate.done" ] && continue; '
           f'[ -f "$d/kumo/qa_blocked.json" ] && continue; '
           f'[ -f "$d/kumo/render_blocked.json" ] && continue; '
           f'cl="{remote_claims(series_id)}/$d"; '
           f'if [ -d "$cl" ] && [ $(( $(date +%s) - $(stat -c %Y "$cl") )) -le {CLAIM_TTL} ]; then continue; fi; '
           f'echo "${{d#ch}}"; done')
    p = ssh_run(cmd, timeout=40)
    if p.returncode != 0:
        return []
    return [x.strip() for x in p.stdout.decode(errors='replace').splitlines() if x.strip()]


def render_claim(series_id: str, key: str) -> bool:
    """Atomically claim a chapter for rendering (shared between catcher-proud local renderers and
    helper render workers via the owner file / stale TTL)."""
    cdir = remote_render_claims(series_id)
    cmd = (f'mkdir -p "{cdir}"; d="{cdir}/ch{key}"; '
           f'if [ -d "$d" ]; then owner=$(cat "$d/owner" 2>/dev/null || true); '
           f'age=$(( $(date +%s) - $(stat -c %Y "$d") )); '
           f'if [ "$age" -gt {CLAIM_TTL} ] && [ "$owner" != "runner" ]; then rm -rf "$d"; '
           f'elif [ "$owner" = "runner" ] && [ "$age" -gt {min(CLAIM_TTL, 600)} ]; then rm -rf "$d"; '
           f'else echo BUSY; exit 0; fi; fi; '
           f'mkdir "$d" 2>/dev/null && echo helper > "$d/owner" && echo CLAIMED || echo BUSY')
    p = ssh_run(cmd, timeout=30)
    return p.returncode == 0 and p.stdout.decode(errors='replace').strip().endswith('CLAIMED')


def release_render_claim(series_id: str, key: str) -> None:
    ssh_run(f'rm -rf "{remote_render_claims(series_id)}/ch{key}"', timeout=30)


def remote_render_candidates(series_id: str) -> list[str]:
    my = remote_my(series_id)
    cdir = remote_render_claims(series_id)
    cmd = (f'cd "{my}" 2>/dev/null || exit 0; for d in ch*; do '
           f'[ -d "$d" ] || continue; [ -f "$d/extract.ok" ] || continue; '
           f'[ -f "$d/kumo/prepare.ok" ] || continue; '
           f'[ -f "$d/kumo/translate.done" ] || continue; '
           f'[ -f "$d/kumo/render.done" ] && continue; '
           f'[ -f "$d/kumo/qa_blocked.json" ] && continue; '
           f'[ -f "$d/kumo/render_blocked.json" ] && continue; '
           f'cl="{cdir}/$d"; '
           f'if [ -d "$cl" ]; then owner=$(cat "$cl/owner" 2>/dev/null || true); '
           f'age=$(( $(date +%s) - $(stat -c %Y "$cl") )); '
           f'if [ "$age" -le {CLAIM_TTL} ] && [ "$owner" != "runner" ]; then continue; fi; '
           f'if [ "$owner" = "runner" ] && [ "$age" -le {min(CLAIM_TTL, 600)} ]; then continue; fi; fi; '
           f'echo "${{d#ch}}"; done')
    p = ssh_run(cmd, timeout=40)
    if p.returncode != 0:
        return []
    return [x.strip() for x in p.stdout.decode(errors='replace').splitlines() if x.strip()]


def remote_state(series_id: str) -> dict:
    p = ssh_run(f'cat "{REMOTE_BASE}/data/{series_id}/state.json" 2>/dev/null || true', timeout=30)
    if p.returncode != 0:
        return {}
    try:
        return json.loads(p.stdout.decode() or '{}')
    except Exception:  # noqa: BLE001
        return {}
