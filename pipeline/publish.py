#!/usr/bin/env python3
"""Publish one translated chapter for any series: Telegram DB channel, D1, index.json and GitHub archive.

Idempotent: an existing published chapter is skipped unless --replace is given.
"""
from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

import requests

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (Paths, archive_label, archive_pdf_rel, db_number, key_is_decimal,
                    key_sort_tuple, load_env, load_series, log, read_json, write_json_atomic)


def tg_send_document(tg_api: str, chat_id: str, pdf_path: Path, caption: str) -> dict:
    last = None
    for attempt in range(4):
        try:
            with open(pdf_path, 'rb') as f:
                r = requests.post(
                    f'{tg_api}/sendDocument',
                    data={'chat_id': chat_id, 'caption': caption},
                    files={'document': (pdf_path.name, f, 'application/pdf')},
                    timeout=300,
                )
            d = r.json()
            if d.get('ok'):
                return d['result']
            last = d
        except Exception as e:  # noqa: BLE001
            last = e
        log('P', f'Telegram upload attempt {attempt + 1} failed: {str(last)[:180]}')
        time.sleep(3 * (attempt + 1))
    raise RuntimeError(f'telegram upload failed: {last}')


def tg_delete_message(tg_api: str, chat_id: str, mid: int) -> bool:
    for attempt in range(1, 6):
        try:
            r = requests.post(f'{tg_api}/deleteMessage', data={'chat_id': chat_id, 'message_id': mid}, timeout=30).json()
            if r.get('ok') or 'message to delete not found' in str(r.get('description', '')):
                return True
        except Exception:  # noqa: BLE001
            pass
        time.sleep(2 * attempt)
    return False


class D1:
    def __init__(self, env: dict[str, str]):
        self.url = f"https://api.cloudflare.com/client/v4/accounts/{env['CF_ACCOUNT_ID']}/d1/database/{env['KUMO_D1_ID']}/query"
        self.headers = {'Authorization': 'Bearer ' + env['CF_API_TOKEN'], 'Content-Type': 'application/json'}

    def query(self, sql: str, params: list | None = None):
        for attempt in range(4):
            try:
                r = requests.post(self.url, headers=self.headers, json={'sql': sql, 'params': params or []}, timeout=40)
                d = r.json()
                if not d.get('success'):
                    raise RuntimeError(f'D1 error: {d.get("errors")}')
                res = d.get('result') or [{}]
                return res[0].get('results', []) if isinstance(res, list) and res else []
            except Exception as e:  # noqa: BLE001
                last = e
                time.sleep(2 * (attempt + 1))
        raise RuntimeError(f'D1 query failed: {last}')


def ensure_index_series(idx: dict, series, folder: str) -> dict:
    arr = idx.setdefault('series', [])
    s = next((x for x in arr if x.get('id') == series.id), None)
    base_fields = {
        'id': series.id,
        'title_en': series.title_en,
        'title_fa': series.title_fa,
        'type': series.type,
        'hashtag': series.hashtag,
        'aliases': list(series.data.get('aliases') or [series.title_en]),
        'status': series.data.get('status', 'Ongoing'),
        'total_chapters': int(series.data.get('total_chapters') or 0),
        'folder': folder,
    }
    if series.data.get('description'):
        base_fields['description'] = series.data['description']
    if s is None:
        s = {**base_fields, 'chapters': []}
        if series.data.get('db_intro_message_id') is not None:
            s['db_intro_message_id'] = series.data['db_intro_message_id']
        arr.append(s)
    else:
        for k, v in base_fields.items():
            s[k] = v
        s.setdefault('chapters', [])
    return s


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--chapter', required=True)
    ap.add_argument('--pdf', required=True)
    ap.add_argument('--translator', default=None)
    ap.add_argument('--replace', action='store_true')
    ap.add_argument('--dry-run', action='store_true', help='validate config/PDF and print planned publish entry without network/git changes')
    args = ap.parse_args()

    series = load_series(args.series)
    paths = Paths(series)
    env = load_env(series.base)
    base_env = {**os.environ, **env, 'KUMO_BASE': str(series.base)}
    key = str(args.chapter).strip()
    pdf = Path(args.pdf)
    if not pdf.exists() or pdf.stat().st_size < 20_000:
        raise SystemExit(f'PDF missing or too small: {pdf}')
    translator = args.translator or series.data.get('translator') or 'KUMO Studio (v0.7.1 ultra)'
    label = key
    num = db_number(key)
    chat_id = env['KUMO_DB_CHAT']
    tg_api = f"https://api.telegram.org/bot{env['KUMO_BOT_TOKEN']}"
    caption = series.caption(label)
    hashtag = f'#Chapter_{label}'
    folder = series.folder
    rel_pdf = archive_pdf_rel(folder, key)
    filename_display = series.final_pdf_name(key)

    # --- index + existing state -----------------------------------------------------------
    idx = read_json(paths.index, None)
    if idx is None:
        idx = {'series': []}
    s = ensure_index_series(idx, series, folder)
    if args.dry_run:
        log('P', f'DRY-RUN ch{key}: series={series.id} folder={folder} number={num} caption={caption!r} archive={rel_pdf}')
        log('P', f'DRY-RUN ch{key}: index series metadata={ {k: s.get(k) for k in ("id","title_en","title_fa","type","status","total_chapters","hashtag","folder")} }')
        log('P', f'DRY-RUN ch{key}: PDF={pdf} size={pdf.stat().st_size} translator={translator}')
        return
    existing = next((c for c in s.get('chapters', []) if str(c.get('chapter_key', c.get('number'))) == key), None)
    if existing is None and not key_is_decimal(key):
        existing = next((c for c in s.get('chapters', []) if c.get('number') == num), None)
    if existing and existing.get('db_message_id') and not args.replace:
        log('P', f'ch{key}: already published on Telegram (message_id={existing["db_message_id"]}), skipping upload')
        entry = existing
        message_id = entry['db_message_id']
        file_id = entry.get('file_id')
    else:
        old_mid = None
        if existing and args.replace and existing.get('db_message_id'):
            old_mid = int(existing['db_message_id'])
            log('P', f'ch{key}: replacing old Telegram message {old_mid}')
        log('P', f'ch{key}: uploading {pdf.name} ({pdf.stat().st_size} bytes)')
        msg = tg_send_document(tg_api, chat_id, pdf, caption)
        message_id = int(msg['message_id'])
        doc = msg.get('document') or {}
        file_id = doc.get('file_id')
        log('P', f'ch{key}: Telegram message_id={message_id} file_id={(file_id or "")[:24]}...')
        if old_mid and old_mid != message_id:
            # delete the superseded upload only after the replacement succeeded
            ok = tg_delete_message(tg_api, chat_id, old_mid)
            log('P', f'ch{key}: delete old message {old_mid}: ok={ok}')

    entry = {
        'number': num,
        'chapter_key': key,
        'title': series.chapter_label(key),
        'hashtag': hashtag,
        'caption': caption,
        'db_message_id': message_id,
        'file_id': file_id,
        'file': rel_pdf,
        'file_name': filename_display,
        'file_url_name': filename_display,
        'size': pdf.stat().st_size,
        'source': series.source,
        'translator': translator,
    }
    chapters = [c for c in s.get('chapters', []) if str(c.get('chapter_key', c.get('number'))) != key]
    chapters.append(entry)
    chapters.sort(key=lambda c: key_sort_tuple(str(c.get('chapter_key', c.get('number')))))
    s['chapters'] = chapters
    write_json_atomic(paths.index, idx)

    # --- D1 upsert series + chapter -------------------------------------------------------
    aliases_json = json.dumps(list(series.data.get('aliases') or [series.title_en]), ensure_ascii=False)
    d1 = D1(env)
    d1.query(
        '''INSERT INTO series (id,title_en,title_fa,type,status,total_chapters,hashtag,aliases,description,db_intro_message_id,folder,cover_file_id)
           VALUES (?,?,?,?,?,?,?,?,?,?,?,NULL)
           ON CONFLICT(id) DO UPDATE SET title_en=excluded.title_en,title_fa=excluded.title_fa,type=excluded.type,
             status=excluded.status,total_chapters=excluded.total_chapters,hashtag=excluded.hashtag,
             aliases=excluded.aliases,description=excluded.description,folder=excluded.folder,updated_at=unixepoch()''',
        [series.id, series.title_en, series.title_fa, series.type, series.data.get('status', 'Ongoing'),
         int(series.data.get('total_chapters') or 0), series.hashtag, aliases_json,
         series.data.get('description', ''), series.data.get('db_intro_message_id'), folder],
    )
    d1.query(
        '''INSERT INTO chapters (series_id, number, title, hashtag, caption, db_message_id, file_id, file_name, size)
           VALUES (?,?,?,?,?,?,?,?,?)
           ON CONFLICT(series_id, number) DO UPDATE SET title=excluded.title, hashtag=excluded.hashtag,
             caption=excluded.caption, db_message_id=excluded.db_message_id, file_id=excluded.file_id,
             file_name=excluded.file_name, size=excluded.size''',
        [series.id, num, entry['title'], hashtag, caption, message_id, file_id, filename_display, entry['size']],
    )
    d1.query('UPDATE series SET updated_at = unixepoch() WHERE id = ?', [series.id])
    log('P', f'ch{key}: D1 updated')

    # --- archive (GitHub) -----------------------------------------------------------------
    archive = paths.archive
    dst = archive / rel_pdf
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(pdf, dst)
    write_json_atomic(archive / 'index.json', idx)
    git_env = {**base_env, 'PATH': str(Path.home() / '.local/bin') + ':' + base_env.get('PATH', '')}
    gh_token_file = Path.home() / '.config' / 'opencode' / 'github-pat'
    if gh_token_file.exists():
        git_env['GH_TOKEN'] = git_token = gh_token_file.read_text().strip()
    else:
        git_token = ''

    def git(args: list[str], check: bool = True):
        p = subprocess.run(['git'] + args, cwd=str(archive), env=git_env, capture_output=True, text=True)
        if check and p.returncode != 0:
            raise RuntimeError(f'git {" ".join(args)} failed: {p.stderr[-400:]}')
        return p

    git(['add', 'index.json', rel_pdf])
    if git(['diff', '--cached', '--quiet'], check=False).returncode != 0:
        git(['commit', '-q', '-m', f'Add {series.title_en} Chapter {label} (Persian, KUMO own translation)'])
    pushed = False
    for attempt in range(4):
        p = git(['push', '-q', 'origin', 'main'], check=False)
        if p.returncode == 0:
            pushed = True
            break
        log('P', f'ch{key}: git push attempt {attempt + 1} failed: {p.stderr[-180:]}')
        time.sleep(3 * (attempt + 1))
    if not pushed:
        raise RuntimeError('git push failed')
    log('P', f'ch{key}: archive committed & pushed ({rel_pdf})')

    # --- per-series tracker ---------------------------------------------------------------
    tr = paths.data / 'published.json'
    pub = read_json(tr, {}) or {}
    pub.setdefault('chapters', {})[key] = {'number': num, 'db_message_id': message_id, 'size': entry['size'],
                                            'at': time.strftime('%Y-%m-%d %H:%M:%S')}
    write_json_atomic(tr, pub)
    log('P', f'ch{key}: DONE chapter {key}')


if __name__ == '__main__':
    main()
