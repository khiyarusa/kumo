#!/usr/bin/env python3
"""Direct source downloaders (no KURU proxy needed).

Implements:
  * MangaPill (mangapill.com) — used by Jujutsu Kaisen, Chainsaw Man, ...
  * MangaRead (mangaread.org) — WordPress manga/manhwa reader (used by Solo Leveling)

Each adapter provides chapter list, chapter page URLs and direct CDN image downloads.
Combined with the VLM OCR backend (`KUMO_OCR_BACKEND=vlm`) this makes extraction independent
of readkuru.com.
"""
from __future__ import annotations

import html as htmllib
import re
import time
from urllib.parse import urljoin

import requests

UA = ('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) '
      'Chrome/124.0 Safari/537.36')
MANGAPILL = 'https://mangapill.com'
MANGAREAD = 'https://www.mangaread.org'
TOPMANHUA = 'https://www.topmanhua.fan'
VORTEX = 'https://vortexscans.org'
MANGADEX_API = 'https://api.mangadex.org'
MANGADEX_UA = 'KumoStudio/1.0 (contact: kumo@example.com)'
SOURCE_HOSTS = {'mangapill': MANGAPILL, 'mangaread': MANGAREAD, 'topmanhua': TOPMANHUA, 'vortex': VORTEX}
DIRECT_SOURCES = ('mangapill', 'mangaread', 'topmanhua', 'vortex')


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


def _clean_chapter_num(text: str) -> tuple[float | int, str] | None:
    m = re.search(r'chapter[\s._/-]*([0-9]+(?:\.[0-9]+)?)', text or '', re.I)
    if not m:
        return None
    num_s = m.group(1)
    try:
        num: float | int = float(num_s) if '.' in num_s else int(num_s)
    except ValueError:
        return None
    return num, num_s


def _chapter_entry(href: str, label_html: str) -> tuple[dict | None, str | None]:
    href = htmllib.unescape(href.strip())
    inner = htmllib.unescape(re.sub(r'<[^>]+>', ' ', label_html or ''))
    inner = re.sub(r'\s+', ' ', inner).strip()
    parsed = _clean_chapter_num(inner) or _clean_chapter_num(href)
    if not parsed:
        return None, None
    num, num_s = parsed
    return {'id': href, 'num': num, 'label': f'Chapter {num_s}'}, str(num)


def mangapill_chapters(source_id: str) -> list[dict]:
    """Return chapters newest-first (same order as KURU expects)."""
    sid = str(source_id).strip().strip('/')
    url = f'{MANGAPILL}/manga/{sid}'
    html = _get(_session(), url).text
    out: list[dict] = []
    seen: set[str] = set()
    for m in re.finditer(r'href="(/chapters/[^"#?]+)"[^>]*>([\s\S]*?)</a>', html):
        ch, key = _chapter_entry(m.group(1).strip(), m.group(2))
        if not ch or not key or key in seen:
            continue
        seen.add(key)
        # mangapill chapter ids are site-relative paths
        ch['id'] = m.group(1).strip()
        out.append(ch)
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
        u = htmllib.unescape(md.group(1).strip())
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


def _madara_series_url(source_id: str, base: str, path: str) -> str:
    sid = str(source_id).strip()
    if sid.startswith(('http://', 'https://')):
        return sid
    return f'{base}/{path.strip("/")}/{sid.strip("/")}'


def _madara_chapters(series_url: str) -> list[dict]:
    """Parse a Madara/WordPress manga theme chapter list (newest-first).

    Handles both `<li class="wp-manga-chapter">` (mangaread) and
    `<div class="wp-manga-chapter">` (topmanhua) list markup, plus an anchor-scan fallback.
    """
    html = _get(_session(), series_url).text
    out: list[dict] = []
    seen: set[str] = set()
    for m in re.finditer(r'<(li|div)[^>]*class=["\'][^"\']*wp-manga-chapter[^"\']*["\'][^>]*>([\s\S]*?)</\1>', html):
        a = re.search(r'<a[^>]+href=["\']([^"\']+)["\'][^>]*>([\s\S]*?)</a>', m.group(2))
        if not a:
            continue
        ch, key = _chapter_entry(a.group(1), a.group(2))
        if not ch or not key or key in seen:
            continue
        seen.add(key)
        out.append(ch)
    if out:
        return out
    # Fallback: anchor scan over chapter links (same order as they appear in the page).
    for m in re.finditer(r'<a[^>]+href=["\']([^"\']*/chapter-[^"\']+)["\'][^>]*>([\s\S]*?)</a>', html):
        ch, key = _chapter_entry(m.group(1), m.group(2))
        if not ch or not key or key in seen:
            continue
        seen.add(key)
        out.append(ch)
    return out


def _madara_pages(chapter_url: str, base: str) -> list[str]:
    html = _get(_session(), chapter_url, referer=base + '/').text
    urls: list[str] = []
    seen: set[str] = set()
    for tag in re.findall(r'<img[^>]+>', html):
        if 'wp-manga-chapter-img' not in tag:
            continue
        md = re.search(r'data-src=["\']([^"\']+)["\']', tag) or re.search(r'src=["\']([^"\']+)["\']', tag)
        if not md:
            continue
        u = htmllib.unescape(md.group(1).strip())
        if not u or u.startswith('data:'):
            continue
        if u.startswith('//'):
            u = 'https:' + u
        elif u.startswith('/'):
            u = urljoin(base, u)
        if u not in seen:
            seen.add(u)
            urls.append(u)
    return urls


def mangaread_chapters(source_id: str) -> list[dict]:
    """MangaRead (WordPress Madara theme) chapter list, newest-first.

    `source_id` is the manga slug (e.g. `solo-leveling-manhwa`) or a full series URL.
    Chapter ids are absolute chapter-page URLs; the chapter number comes from the visible
    label ("Chapter 93") so non-numeric slugs such as `chapter-93_1` still map to key `93`.
    """
    return _madara_chapters(_madara_series_url(source_id, MANGAREAD, 'manga'))


def mangaread_pages(chapter_id: str) -> list[str]:
    """Page image URLs from a MangaRead chapter page, in reading order."""
    cid = str(chapter_id).strip()
    url = cid if cid.startswith('http') else urljoin(MANGAREAD + '/', cid.lstrip('/'))
    return _madara_pages(url, MANGAREAD)


def topmanhua_chapters(source_id: str) -> list[dict]:
    """TopManhua (WordPress Madara theme) chapter list, newest-first.

    `source_id` is the series slug (e.g. `the-ancient-sovereign-of-eternity`) or full URL.
    """
    return _madara_chapters(_madara_series_url(source_id, TOPMANHUA, 'manhua'))


def topmanhua_pages(chapter_id: str) -> list[str]:
    """Page image URLs from a TopManhua chapter page, in reading order."""
    cid = str(chapter_id).strip()
    url = cid if cid.startswith('http') else urljoin(TOPMANHUA + '/', cid.lstrip('/'))
    return _madara_pages(url, TOPMANHUA)


def _vortex_slug(source_id: str) -> str:
    sid = str(source_id).strip().strip('/')
    if sid.startswith(('http://', 'https://')):
        m = re.search(r'/series/([^/?#]+)', sid)
        if m:
            return m.group(1)
    return sid


def vortex_chapters(source_id: str) -> list[dict]:
    """Vortex Scans series chapter list, newest-first (numeric chapter slugs)."""
    slug = _vortex_slug(source_id)
    series_url = f'{VORTEX}/series/{slug}'
    html = _get(_session(), series_url, referer=VORTEX + '/').text
    nums = {int(x) for x in re.findall(r'slug:"chapter-(\d+)"', html)}
    if not nums:
        nums = {int(x) for x in re.findall(rf'/series/{re.escape(slug)}/chapter-(\d+)', html)}
    out: list[dict] = []
    for n in sorted(nums, reverse=True):
        out.append({'id': f'{series_url}/chapter-{n}', 'num': n, 'label': f'Chapter {n}'})
    return out


def vortex_pages(chapter_id: str) -> list[str]:
    """Page image URLs from a Vortex Scans chapter reader page, in reading order."""
    cid = str(chapter_id).strip()
    url = cid if cid.startswith('http') else f'{VORTEX}/series/{_vortex_slug(cid)}/chapter-{cid}'
    html = _get(_session(), url, referer=VORTEX + '/').text
    i = html.find('comic-images-wrapper')
    seg = html[i:] if i >= 0 else ''
    urls: list[str] = []
    seen: set[str] = set()
    for m in re.finditer(r'<img[^>]+(?:data-src|src)=["\']([^"\']+)["\']', seg):
        u = htmllib.unescape(m.group(1).strip())
        if 'storage.vortexscans.org/upload/series/' not in u or '/featured/' in u:
            continue
        if u not in seen:
            seen.add(u)
            urls.append(u)
    return urls


def _mangadex_uuid(chapter_id: str) -> str:
    s = str(chapter_id).strip()
    if s.startswith('md:'):
        s = s[3:]
    m = re.search(r'([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})', s)
    return m.group(1) if m else s


def mangadex_pages(chapter_id: str) -> list[str]:
    """Page image URLs for a MangaDex chapter id via the public at-home API.

    The API requires a non-browser User-Agent (browser UAs receive a Cloudflare challenge).
    Chapter ids can be a raw UUID or a `https://mangadex.org/chapter/<uuid>` URL.
    """
    cid = _mangadex_uuid(chapter_id)
    sess = _session()
    sess.headers.update({'user-agent': MANGADEX_UA, 'accept': 'application/json'})
    r = _get(sess, f'{MANGADEX_API}/at-home/server/{cid}', timeout=45, retries=4)
    d = r.json()
    base = str(d.get('baseUrl') or '').rstrip('/')
    ch = d.get('chapter') or {}
    hsh = ch.get('hash') or ''
    files = ch.get('data') or []
    mode = 'data'
    if not files:
        files = ch.get('dataSaver') or []
        mode = 'data-saver'
    if not base or not hsh or not files:
        raise RuntimeError(f'mangadex at-home failed for {cid}')
    return [f'{base}/{mode}/{hsh}/{f}' for f in files]


def direct_image(source: str, url: str, timeout: int = 60) -> bytes:
    """Download a page image directly from the source CDN."""
    if url.startswith('//'):
        url = 'https:' + url
    src = (source or '').lower()
    host = re.sub(r'^https?://([^/]+).*', r'\1', url.lower())
    sess = _session()
    referer: str | None = None
    if host.endswith('.mangadex.network') or 'mangadex.org' in host:
        sess.headers['user-agent'] = MANGADEX_UA
    elif 'storage.vortexscans.org' in host or src == 'vortex':
        referer = VORTEX + '/'
    elif '2xstorage.com' in host or 'zinmanga1.com' in host or src == 'topmanhua':
        referer = TOPMANHUA + '/'
    elif 'mangaread.org' in host or src == 'mangaread':
        referer = MANGAREAD + '/'
    elif src == 'mangapill' or 'readdetectiveconan' in host:
        referer = MANGAPILL + '/'
    else:
        h = SOURCE_HOSTS.get(src)
        referer = (h + '/') if h else None
    data = _get(sess, url, referer=referer, timeout=timeout, retries=4).content
    if len(data) < 200:
        raise RuntimeError(f'tiny image ({len(data)}b)')
    return data
