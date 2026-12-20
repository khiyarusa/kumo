#!/usr/bin/env python3
"""Direct source downloaders (no KURU proxy needed).

Currently implements MangaPill (used by Jujutsu Kaisen, Chainsaw Man, ...): chapter list,
chapter page URLs and direct CDN image downloads. Combined with the VLM OCR backend
(`KUMO_OCR_BACKEND=vlm`) this makes extraction independent of readkuru.com.
"""
from __future__ import annotations

import re
import time
from urllib.parse import urljoin

import requests

UA = ('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) '
      'Chrome/124.0 Safari/537.36')
MANGAPILL = 'https://mangapill.com'


def _session() -> requests.Session:
    s = requests.Session()
    s.headers.update({'user-agent': UA, 'accept': 'text/html,application/xhtml+xml,*/*;q=0.8'})
    return s


def _get(session: requests.Session, url: str, referer: str | None = None, timeout: int = 45,
         retries: int = 3) -> requests.Response:
    last = None
    for attempt in range(retries):
        try:
            h = {'referer': referer} if referer else {}
            r = session.get(url, headers=h, timeout=timeout)
            if r.status_code == 200:
                return r
            last = RuntimeError(f'HTTP {r.status_code}')
        except Exception as e:  # noqa: BLE001
            last = e
        time.sleep(1.2 * (attempt + 1))
    raise RuntimeError(f'direct fetch failed {url}: {last}')


def mangapill_chapters(source_id: str) -> list[dict]:
    """Return chapters newest-first (same order as KURU expects)."""
    sid = str(source_id).strip().strip('/')
    url = f'{MANGAPILL}/manga/{sid}'
    html = _get(_session(), url).text
    out: list[dict] = []
    seen: set[str] = set()
    for m in re.finditer(r'href="(/chapters/[^"#?]+)"[^>]*>([\s\S]*?)</a>', html):
        href = m.group(1).strip()
        if href in seen:
            continue
        seen.add(href)
        inner = re.sub(r'<[^>]+>', ' ', m.group(2))
        inner = re.sub(r'\s+', ' ', inner).strip()
        label = inner
        mm = re.search(r'chapter\s*([0-9]+(?:\.[0-9]+)?)', inner, re.I)
        if not mm:
            mm = re.search(r'chapter\s*([0-9]+(?:\.[0-9]+)?)', href, re.I)
        if not mm:
            continue
        num_s = mm.group(1)
        try:
            num: float | int = float(num_s) if '.' in num_s else int(num_s)
        except ValueError:
            num = num_s
        label = f'Chapter {num_s}'
        out.append({'id': href, 'num': num, 'label': label})
    return out


def mangapill_pages(chapter_id: str) -> list[str]:
    cid = str(chapter_id).strip()
    url = cid if cid.startswith('http') else urljoin(MANGAPILL + '/', cid.lstrip('/'))
    html = _get(_session(), url, referer=MANGAPILL + '/').text
    urls: list[str] = []
    seen: set[str] = set()
    for m in re.finditer(r'<img[^>]+class="[^"]*js-page[^"]*"[^>]*>', html):
        tag = m.group(0)
        md = re.search(r'data-src="([^"]+)"', tag) or re.search(r'src="([^"]+)"', tag)
        if not md:
            continue
        u = md.group(1).strip()
        if u.startswith('//'):
            u = 'https:' + u
        elif u.startswith('/'):
            u = urljoin(MANGAPILL, u)
        if u not in seen:
            seen.add(u)
            urls.append(u)
    if not urls:
        # fallback: any CDN image reference in page order
        for u in re.findall(r'https://cdn\.readdetectiveconan\.com/file/mangap/[^"\'\s<>]+', html):
            if u not in seen:
                seen.add(u)
                urls.append(u)
    return urls


def direct_image(source: str, url: str, timeout: int = 60) -> bytes:
    """Download a page image directly from the source CDN."""
    if url.startswith('//'):
        url = 'https:' + url
    src = (source or '').lower()
    referer = MANGAPILL + '/' if src == 'mangapill' else None
    data = _get(_session(), url, referer=referer, timeout=timeout, retries=4).content
    if len(data) < 200:
        raise RuntimeError(f'tiny image ({len(data)}b)')
    return data
