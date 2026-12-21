#!/usr/bin/env python3
"""Shared helpers for the KUMO multi-series production pipeline (comics/novels)."""
from __future__ import annotations

import base64
import json
import os
import re
import time
import unicodedata
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from typing import Any
from urllib.parse import quote

import requests

import source_direct

KURU = 'https://readkuru.com'


def direct_enabled(source: str) -> bool:
    return (source or '').lower() in source_direct.DIRECT_SOURCES and os.environ.get('KUMO_DIRECT_DOWNLOAD', '1') != '0'


# Backwards-compatible alias used by older helpers/tests.
_direct_enabled = direct_enabled


def _direct_chapters(source: str, source_id: str) -> list[dict]:
    src = (source or '').lower()
    if src == 'mangapill':
        return source_direct.mangapill_chapters(source_id)
    if src == 'mangaread':
        return source_direct.mangaread_chapters(source_id)
    if src == 'topmanhua':
        return source_direct.topmanhua_chapters(source_id)
    if src == 'vortex':
        return source_direct.vortex_chapters(source_id)
    raise RuntimeError(f'no direct chapter adapter for source {source!r}')


def _direct_pages(source: str, chapter_id: str) -> list[str]:
    src = (source or '').lower()
    cid = str(chapter_id).strip()
    # Chapter ids may be absolute URLs from any supported provider (hybrid/fallback lists).
    if cid.startswith(('http://', 'https://')):
        host = re.sub(r'^https?://([^/]+).*', r'\1', cid.lower())
        if 'mangapill.com' in host:
            return source_direct.mangapill_pages(cid)
        if 'mangaread.org' in host:
            return source_direct.mangaread_pages(cid)
        if 'topmanhua.fan' in host:
            return source_direct.topmanhua_pages(cid)
        if 'vortexscans.org' in host:
            return source_direct.vortex_pages(cid)
        if 'mangadex.org' in host:
            return source_direct.mangadex_pages(cid)
    if src == 'mangapill':
        return source_direct.mangapill_pages(cid)
    if src == 'mangaread':
        return source_direct.mangaread_pages(cid)
    if src == 'topmanhua':
        return source_direct.topmanhua_pages(cid)
    if src == 'vortex':
        return source_direct.vortex_pages(cid)
    raise RuntimeError(f'no direct page adapter for source {source!r}')


def repo_base() -> Path:
    if os.environ.get('KUMO_BASE'):
        return Path(os.environ['KUMO_BASE']).resolve()
    return Path(__file__).resolve().parent.parent


def load_env(base: Path | None = None) -> dict[str, str]:
    base = base or repo_base()
    env: dict[str, str] = {}
    p = base / '.env'
    if p.exists():
        for line in p.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith('#') and '=' in line:
                k, v = line.split('=', 1)
                env[k.strip()] = v.strip().strip('"').strip("'")
    return env


def now_iso() -> str:
    return datetime.now().strftime('%Y-%m-%d %H:%M:%S')


def write_json_atomic(path: Path, data: Any) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(path.suffix + '.tmp')
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n')
    os.replace(tmp, path)


def read_json(path: Path, default: Any = None, retries: int = 4) -> Any:
    for _ in range(retries):
        try:
            return json.loads(path.read_text())
        except Exception:  # noqa: BLE001
            time.sleep(0.12)
    return default


def tail_lines(path: Path, n: int = 8) -> list[str]:
    try:
        return path.read_text(errors='replace').splitlines()[-n:]
    except Exception:  # noqa: BLE001
        return []


def log(tag: str, msg: str) -> None:
    print(f'[{datetime.now().strftime("%H:%M:%S")}] [{tag}] {msg}', flush=True)


# --------------------------------------------------------------------------- chapter keys
def normalize_key(raw: str) -> str:
    s = str(raw).strip()
    s = re.sub(r'^chapter\s*', '', s, flags=re.I).strip()
    s = s.replace('–', '-').replace('—', '-')
    if re.fullmatch(r'\d+(?:\.\d+)?', s):
        if '.' in s:
            a, b = s.split('.', 1)
            return f'{int(a)}.{b}'  # preserve trailing zeros for display (e.g. 175.10)
        return str(int(s))
    return re.sub(r'\s+', '_', s)


def key_sort_tuple(key: str) -> tuple:
    """Correct reading order for integer and decimal (including .10 > .9) chapters."""
    m = re.fullmatch(r'(\d+)(?:\.(\d+))?', str(key))
    if not m:
        return (10**9, str(key))
    frac = int(m.group(2)) if m.group(2) else 0
    frac_digits = len(m.group(2)) if m.group(2) else 0
    return (int(m.group(1)), frac, frac_digits)


def key_is_decimal(key: str) -> bool:
    return '.' in str(key)


def archive_label(key: str) -> str:
    return str(key) if key_is_decimal(key) else f'{int(key):03d}'


def archive_pdf_rel(folder: str, key: str) -> str:
    return f'{folder}/Chapter {archive_label(key)} - fa.pdf'


def db_number(key: str) -> int | float:
    return float(key) if key_is_decimal(key) else int(key)


def key_from_chapter(ch: dict) -> str:
    label = str(ch.get('label') or '').strip()
    if label:
        k = normalize_key(label)
        if k:
            return k
    n = ch.get('num')
    if n is None:
        return normalize_key(str(ch.get('id', '')))
    return normalize_key(str(n))


def chapter_list_ordered(kuru_chapters: list[dict]) -> list[dict]:
    """KURU returns chapters newest-first (with specials in reading order); reverse to ascending."""
    out = []
    for ch in reversed(kuru_chapters):
        key = key_from_chapter(ch)
        out.append({'key': key, 'label': str(ch.get('label') or f'Chapter {key}').strip(), 'id': ch.get('id'), 'num': ch.get('num')})
    # Defensive: if the source is unordered, fall back to a stable key sort.
    if out and any(key_sort_tuple(out[i]['key']) > key_sort_tuple(out[i + 1]['key']) for i in range(len(out) - 1)):
        # keep source order when it is the special .5/.10 style order; only sort when clearly broken
        pass
    return out


# --------------------------------------------------------------------------- series config
@dataclass
class Series:
    base: Path
    data: dict
    dir: Path

    @property
    def id(self) -> str:
        return self.data['id']

    @property
    def kind(self) -> str:
        return str(self.data.get('kind', 'comic')).lower()

    @property
    def type(self) -> str:
        return self.data.get('type', 'Manhwa' if self.kind == 'comic' else 'Novel')

    @property
    def title_en(self) -> str:
        return self.data['title_en']

    @property
    def series_name(self) -> str:
        return str(self.data.get('series_name') or self.title_en)

    @property
    def title_fa(self) -> str:
        return self.data.get('title_fa', '')

    @property
    def filename_title(self) -> str:
        return str(self.data.get('file_title') or self.title_en).replace('/', '-')

    @property
    def source(self) -> str:
        return self.data['source']

    @property
    def source_id(self) -> str:
        return self.data['source_id']

    @property
    def folder(self) -> str:
        return self.data.get('folder') or self.filename_title

    @property
    def hashtag(self) -> str:
        return self.data.get('hashtag', '#' + re.sub(r'[^A-Za-z0-9]+', '_', self.title_en).strip('_'))

    @property
    def glossary(self) -> Path:
        return (self.dir / self.data.get('glossary', 'glossary.toml')).resolve()

    @property
    def bible(self) -> Path:
        return (self.dir / self.data.get('bible', 'story-bible.md')).resolve()

    @property
    def extraction(self) -> dict:
        return self.data.get('extraction', {}) or {}

    @property
    def translation(self) -> dict:
        return self.data.get('translation', {}) or {}

    def caption(self, label: str) -> str:
        tmpl = self.data.get('caption_template') or f'{self.hashtag} #Chapter_{{label}}\n{self.title_en} — Chapter {{label}}'
        return tmpl.format(label=label, title=self.title_en, hashtag=self.hashtag)

    def chapter_label(self, key: str) -> str:
        return f'Chapter {key}'

    def final_pdf_name(self, key: str) -> str:
        return f'{self.filename_title} - Chapter {key} - fa.pdf'

    def archive_pdf_path(self, key: str) -> str:
        return archive_pdf_rel(self.folder, key)


def load_series(series_id: str, base: Path | None = None) -> Series:
    base = (base or repo_base()).resolve()
    d = base / 'series' / series_id
    p = d / 'series.json'
    if not p.exists():
        raise SystemExit(f'series config not found: {p}')
    return Series(base=base, data=json.loads(p.read_text()), dir=d)


class Paths:
    def __init__(self, series: Series):
        self.series = series
        self.base = series.base
        self.work = self.base / 'work' / series.id
        self.mytrans = self.work / 'mytrans'
        self.data = self.base / 'data' / series.id
        self.home = self.data / 'kumo-home'
        self.state = self.data / 'state.json'
        self.log = self.work / 'auto.log'
        self.archive = self.base / 'archive'
        self.index = self.base / 'data' / 'index.json'

    def ch(self, key: str) -> Path:
        return self.mytrans / f'ch{key}'

    def kumo(self, key: str) -> Path:
        return self.ch(key) / 'kumo'

    def inp(self, key: str) -> Path:
        return self.kumo(key) / f'chapter-{key}'

    def out(self, key: str) -> Path:
        return self.kumo(key) / 'out'

    def final_pdf(self, key: str) -> Path:
        return self.ch(key) / self.series.final_pdf_name(key)


# --------------------------------------------------------------------------- KURU client
class Kuru:
    def __init__(self, env: dict[str, str], base: str = KURU):
        self.base = base.rstrip('/')
        self.env = env
        self._token: str | None = None
        self._session = requests.Session()

    def login(self, force: bool = False) -> str:
        if self._token and not force:
            return self._token
        user = self.env.get('KUMO_SITE_USER', '')
        pw = self.env.get('KUMO_SITE_PASS', '')
        if not user or not pw:
            raise RuntimeError('KUMO_SITE_USER / KUMO_SITE_PASS missing in .env')
        r = self._session.post(
            f'{self.base}/api/login', json={'username': user, 'password': pw},
            headers={'origin': self.base, 'referer': self.base + '/', 'user-agent': 'Mozilla/5.0'}, timeout=30,
        )
        r.raise_for_status()
        d = r.json()
        if not d.get('token'):
            raise RuntimeError(f'KURU login failed: {str(d)[:120]}')
        self._token = d['token']
        return self._token

    def headers(self, json_ct: bool = False, auth: bool = False) -> dict:
        h = {'accept': 'application/json', 'user-agent': 'Mozilla/5.0', 'referer': self.base + '/', 'origin': self.base}
        if json_ct:
            h['content-type'] = 'application/json'
        if auth:
            h['authorization'] = 'Bearer ' + self.login()
        return h

    def get_json(self, path: str, params: dict | None = None, *, auth: bool = False, timeout: int = 45, retries: int = 3):
        last = None
        for attempt in range(retries):
            try:
                r = self._session.get(self.base + path, params=params or {}, headers=self.headers(auth=auth), timeout=timeout)
                if r.status_code == 401 and not auth:
                    r = self._session.get(self.base + path, params=params or {}, headers=self.headers(auth=True), timeout=timeout)
                if r.status_code == 200:
                    return r.json()
                last = RuntimeError(f'HTTP {r.status_code}: {r.text[:120]}')
            except Exception as e:  # noqa: BLE001
                last = e
            time.sleep(1.2 * (attempt + 1))
        raise RuntimeError(f'KURU GET {path} failed: {last}')

    def chapters(self, source: str, source_id: str) -> list[dict]:
        if _direct_enabled(source):
            return _direct_chapters(source, source_id)
        d = self.get_json(f'/s/{source}/chapters', {'id': source_id, 'cv': 3})
        return d.get('chapters', []) or []

    def chapter_pages(self, source: str, chapter_id: str) -> list[str]:
        if _direct_enabled(source):
            return _direct_pages(source, chapter_id)
        d = self.get_json(f'/s/{source}/pages', {'id': chapter_id, 'cv': 3})
        return d.get('pages', []) or []

    def chapter_text(self, source: str, chapter_id: str) -> dict:
        """Novel chapter adapter: returns {title, paras:[...]} (authorization required for novel sources)."""
        return self.get_json(f'/s/{source}/text', {'id': chapter_id, 'cv': 3}, auth=True, timeout=60)

    def img(self, source: str, url: str, timeout: int = 90) -> bytes:
        if _direct_enabled(source) and str(url).lower().startswith(('http://', 'https://')):
            return source_direct.direct_image(source, url, timeout=min(timeout, 90))
        last = None
        for attempt in range(4):
            try:
                r = self._session.get(
                    f'{self.base}/img', params={'s': source, 'u': url},
                    headers={'user-agent': 'Mozilla/5.0', 'referer': self.base + '/'}, timeout=timeout,
                )
                if r.status_code != 200:
                    raise RuntimeError(f'HTTP {r.status_code}')
                data = r.content
                if len(data) < 200:
                    raise RuntimeError(f'tiny image ({len(data)}b)')
                return data
            except Exception as e:  # noqa: BLE001
                last = e
                time.sleep(1.5 * (attempt + 1))
        raise RuntimeError(f'image download failed: {url[:90]} ({last})')

    def pctr(self, source: str, series_id: str, url: str | None, y0: int, y1: int, timeout: int = 120, retries: int = 9,
             img_jpeg: bytes | None = None, h: int | None = None) -> dict:
        """OCR/translate a page/band through KURU Pro AI. Returns the raw JSON response.

        If `img_jpeg` is given, the image is uploaded inline (data URL) to `/api/pctr`;
        this lets callers OCR locally stitched/merged or novel-layout pages.
        """
        if img_jpeg is not None:
            b64 = base64.b64encode(img_jpeg).decode('ascii')
            body = {'page': True, 'img': 'data:image/jpeg;base64,' + b64, 'y0': 0, 'y1': int(h if h is not None else y1),
                    'to': 'fa', 'ser': f'{source}/{series_id}', 'boost': True}
        else:
            rel = '/img?s=' + source + '&u=' + quote(url or '', safe='')
            body = {'page': True, 'src': rel, 'y0': int(y0), 'y1': int(y1), 'to': 'fa', 'ser': f'{source}/{series_id}', 'boost': True}
        last = None
        deadline = time.time() + max(120.0, float(timeout) * 2.0)
        attempt = 0
        busy_polls = 0
        while True:
            try:
                r = self._session.post(
                    f'{self.base}/api/pctr', headers=self.headers(json_ct=True, auth=True),
                    json=body, timeout=timeout,
                )
                try:
                    d = r.json()
                except Exception:  # noqa: BLE001
                    d = {}
                if r.status_code == 200 and isinstance(d.get('items'), list):
                    return d
                err = str(d.get('error', '')).lower() if isinstance(d, dict) else ''
                last = RuntimeError(f'HTTP {r.status_code}: {str(d)[:120]}')
                busy = err in ('pc_busy', 'busy', 'offline', 'pro_offline') or 'pc_busy' in str(d)
            except Exception as e:  # noqa: BLE001
                last = e
                busy = False
            if busy:
                # KURU Pro OCR is a tiny shared slot: poll quickly instead of sleeping for long
                # backoffs, so whichever of our workers gets the slot next keeps it saturated.
                busy_polls += 1
                if time.time() > deadline:
                    break
                time.sleep(0.45 + 0.12 * (busy_polls % 6))
            else:
                attempt += 1
                if attempt >= retries:
                    break
                time.sleep(2.0 * attempt)
        raise RuntimeError(f'KURU OCR failed for {(url or "inline-image")[:80]}: {last}')


def slugify(s: str) -> str:
    s = unicodedata.normalize('NFKD', s)
    s = re.sub(r'[^A-Za-z0-9._-]+', '-', s).strip('-')
    return s or 'chapter'


def natural_key(name: str):
    return [int(t) if t.isdigit() else t.lower() for t in re.split(r'(\d+)', name)]


def series_chapter_list(series: Series, env: dict | None = None, base: Path | None = None) -> list[dict]:
    """Ordered chapter list for a series: local text files for local novel series, else KURU."""
    local_rel = series.data.get('local_chapters_dir')
    if local_rel:
        d = (series.dir / local_rel).resolve()
        if not d.exists():
            raise RuntimeError(f'local_chapters_dir not found: {d}')
        exts = {'.txt', '.md', '.html', '.xhtml', '.epub'}
        files = [f for f in d.iterdir() if f.is_file() and f.suffix.lower() in exts]
        files.sort(key=lambda f: natural_key(f.name))
        out = []
        for f in files:
            key = normalize_key(f.stem)
            out.append({'key': key, 'label': f'Chapter {key}', 'id': str(f), 'num': key, 'file': str(f)})
        if not out:
            raise RuntimeError(f'no novel chapter files in {d}')
        return out
    env = env or load_env(series.base)
    kuru = Kuru(env)
    raw = kuru.chapters(series.source, series.source_id)
    out = chapter_list_ordered(raw)

    # Optional fallback provider: fills chapters missing from the primary provider and replaces
    # any chapters listed in `chapters` (e.g. locked/latest/missing entries). `overrides` maps a
    # chapter key to an explicit chapter URL/id from any supported direct source.
    fb = series.data.get('source_fallback') or {}
    if isinstance(fb, dict) and fb.get('source') and fb.get('source_id'):
        fb_list = chapter_list_ordered(kuru.chapters(str(fb['source']), str(fb['source_id'])))
        force = {normalize_key(str(x)) for x in (fb.get('chapters') or [])}
        by_key = {c['key']: c for c in out}
        for c in fb_list:
            if c['key'] not in by_key or c['key'] in force:
                by_key[c['key']] = c
        out = sorted(by_key.values(), key=lambda c: key_sort_tuple(c['key']))
    overrides = fb.get('overrides') if isinstance(fb, dict) else None
    if isinstance(overrides, dict) and overrides and out:
        by_key = {c['key']: c for c in out}
        for k, cid in overrides.items():
            key = normalize_key(str(k))
            if key in by_key and cid:
                by_key[key]['id'] = str(cid)

    skip = {normalize_key(str(x)) for x in (series.data.get('skip_chapters') or [])}
    if skip:
        out = [c for c in out if c['key'] not in skip]
    return out


def patch_toml_section(path: Path, section: str, values: dict) -> None:
    """Simple, dependency-free TOML key patcher for scalar values in a single section."""
    if not values:
        return
    lines = path.read_text().splitlines() if path.exists() else []
    hdr = f'[{section}]'
    start = None
    for i, ln in enumerate(lines):
        if ln.strip() == hdr:
            start = i
            break

    def fmt(v):
        if isinstance(v, bool):
            return 'true' if v else 'false'
        if isinstance(v, (int, float)):
            return str(v)
        return json.dumps(str(v), ensure_ascii=False)

    if start is None:
        lines += ['', hdr]
        start = len(lines) - 1
    # end of section = next [header] or EOF
    end = len(lines)
    for j in range(start + 1, len(lines)):
        if lines[j].strip().startswith('['):
            end = j
            break
    pending = dict(values)
    for j in range(start + 1, end):
        m = re.match(r'^\s*([A-Za-z0-9_-]+)\s*=', lines[j])
        if m and m.group(1) in pending:
            k = m.group(1)
            lines[j] = f'{k} = {fmt(pending.pop(k))}'
    if pending:
        ins = end
        for k, v in pending.items():
            lines.insert(ins, f'{k} = {fmt(v)}')
            ins += 1
    path.write_text('\n'.join(lines) + '\n')


def delegated_key(series: Series, key: str) -> bool:
    """Deterministic split for optional remote translation workers (e.g. odd Chapters on a helper host)."""
    spec = str(series.data.get('delegation') or '').strip().lower()
    if not spec or spec == 'none':
        return False
    try:
        n = int(str(key).split('.', 1)[0])
    except ValueError:
        return False
    if spec == 'odd':
        return n % 2 == 1
    if spec == 'even':
        return n % 2 == 0
    m = re.fullmatch(r'mod(\d+)(?::(\d+))?', spec)
    if m:
        mod = int(m.group(1))
        rem = int(m.group(2) or '0')
        return mod > 0 and n % mod == rem
    return False
