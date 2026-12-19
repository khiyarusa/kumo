#!/usr/bin/env python3
"""Extract a novel chapter from a KURU novel source into a KUMO-novel-ready text file."""
from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import Kuru, Paths, key_from_chapter, load_env, load_series, log, now_iso, series_chapter_list, write_json_atomic


def paragraphs_from(payload: dict) -> tuple[str, list[str]]:
    title = str(payload.get('title') or '').strip()
    paras = payload.get('paras') or payload.get('paragraphs')
    if isinstance(paras, list):
        paras = [str(x).strip() for x in paras if str(x).strip()]
    else:
        paras = []
    if not paras:
        txt = payload.get('text') or payload.get('content') or ''
        if isinstance(txt, list):
            paras = [str(x).strip() for x in txt if str(x).strip()]
        elif isinstance(txt, str):
            import re
            paras = [re.sub(r'\s+', ' ', p).strip() for p in re.split(r'\n\s*\n+', txt) if p.strip()]
    return title, paras


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--chapter', required=True)
    ap.add_argument('--force', action='store_true')
    args = ap.parse_args()
    series = load_series(args.series)
    if series.kind != 'novel':
        raise SystemExit(f'{series.id} is not a novel series')
    paths = Paths(series)
    key = str(args.chapter).strip()
    work = paths.ch(key)
    kd = paths.kumo(key)
    inp = paths.inp(key)
    if (work / 'extract.ok').exists() and (work / 'extract.json').exists() and not args.force:
        log('E', f'ch{key}: novel already extracted')
        return
    work.mkdir(parents=True, exist_ok=True)
    kd.mkdir(parents=True, exist_ok=True)
    inp.mkdir(parents=True, exist_ok=True)
    env = load_env(series.base)
    chs = series_chapter_list(series, env)
    ch = next((c for c in chs if c.get('key') == key), None)
    if not ch:
        cands = [c for c in chs if str(c.get('num')) == key]
        if len(cands) == 1:
            ch = cands[0]
    if not ch:
        raise SystemExit(f'chapter {key!r} not found for {series.id}')
    title = ''
    local_file = ch.get('file')
    if local_file:
        src = Path(local_file)
        if not src.exists():
            raise SystemExit(f'local chapter file missing: {src}')
        ext = src.suffix.lower() or '.txt'
        input_name = 'chapter' + ('.txt' if ext in ('.txt', '.md', '.html', '.xhtml') else '.epub')
        shutil.copy2(src, inp / input_name)
        title = src.stem
        paras = 1
        chars = (inp / input_name).stat().st_size
        chapter_id = str(src)
    else:
        kuru = Kuru(env)
        payload = kuru.chapter_text(series.source, ch['id'])
        title, paras_list = paragraphs_from(payload)
        if not paras_list:
            raise SystemExit(f'ch{key}: no paragraphs returned by KURU text API (keys: {list(payload.keys())})')
        heading = f'Chapter {key}'
        lines = [heading]
        if title and title.lower() != heading.lower():
            lines.append(title)
        txt = '\n'.join(lines) + '\n\n' + '\n\n'.join(paras_list) + '\n'
        input_name = 'chapter.txt'
        (inp / input_name).write_text(txt)
        paras = len(paras_list)
        chars = len(txt)
        chapter_id = ch['id']
    meta = {
        'schema': 2, 'series': series.id, 'chapter': key, 'source': series.source,
        'source_id': series.source_id, 'chapter_id': chapter_id, 'title': title,
        'paragraphs': paras, 'chars': chars, 'done': True, 'at': now_iso(),
    }
    write_json_atomic(work / 'extract.json', meta)
    write_json_atomic(work / 'extract.ok', {'chapter': key, 'at': now_iso(), 'kind': 'novel'})
    prep = {'schema': 2, 'series': series.id, 'chapter': key, 'mode': 'novel', 'pages': 1,
            'bubbles': paras, 'input': input_name, 'paragraphs': paras, 'at': now_iso()}
    write_json_atomic(kd / 'prepare.json', prep)
    write_json_atomic(kd / 'prepare.ok', {'chapter': key, 'at': now_iso(), 'pages': 1, 'bubbles': paras})
    log('E', f'ch{key}: novel extracted — {paras} paragraph(s), {chars} bytes')


if __name__ == '__main__':
    main()
