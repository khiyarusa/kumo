#!/usr/bin/env python3
"""Alternate-source fallback for comic chapters whose primary pages are ad placeholders.

Some sources replace older chapters with a handful of identical "READ CHAPTER HERE" ad images
(e.g. TBATE chapter 70 on Thunderscans). When the primary extraction looks like a placeholder
and the series config has a `fallback` block (currently provider `manhwa18`), this module
downloads the chapter's real long-strip pages directly, splits them into short slices, stitched
overlapping OCR bands and writes the same `extract.json` schema as `extract_comic.py`
(mode=`slices`) so `prepare_comic.py` handles the rest unchanged.
"""
from __future__ import annotations

import concurrent.futures
import os
import re
import time
from pathlib import Path

from common import Kuru, Paths, Series, load_env, log, now_iso, write_json_atomic
import vlm_ocr

UA = ('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) '
      'Chrome/124.0 Safari/537.36')
AD_RE = re.compile(r'READ\s+CHAPTER\s+HER|READ\s+HERE|ULTMANGA\.COM', re.I)
IMG_RE = re.compile(r'https://img\d*\.manhwa18\.cc/uploads/[^"\'\s<>\\]+?\.(?:jpg|jpeg|png|webp)', re.I)


def looks_placeholder(dims: list, ocr_results: list | None = None, ocr_bands: list | None = None) -> bool:
    """True when every page is the tiny 500x600 ad card or all OCR text is ad boilerplate."""
    if dims and all(int(w) == 500 and int(h) == 600 for w, h in dims):
        return True
    texts: list[str] = []
    for o in (ocr_results or []):
        for it in (o.get('items') or []):
            s = str(it.get('s') or '').strip()
            if s:
                texts.append(s)
    for b in (ocr_bands or []):
        for it in (b.get('items') or []):
            s = str(it.get('s') or '').strip()
            if s:
                texts.append(s)
    if len(texts) < 3:
        return False
    matched = sum(1 for t in texts if AD_RE.search(t))
    return matched >= max(3, int(len(texts) * 0.8))


def _fetch_manhwa18_urls(fb: dict, key: str, session) -> list[str]:
    base = str(fb['series_url']).rstrip('/')
    url = f'{base}/chapter-{key}'
    last = None
    for attempt in range(3):
        try:
            r = session.get(url, timeout=40, headers={'user-agent': UA, 'referer': str(fb.get('referer') or base + '/')})
            r.raise_for_status()
            urls: list[str] = []
            seen: set[str] = set()
            for u in IMG_RE.findall(r.text):
                u = u.replace('&amp;', '&')
                if u not in seen:
                    seen.add(u)
                    urls.append(u)
            if urls:
                return urls
            last = RuntimeError('no image urls in page')
        except Exception as e:  # noqa: BLE001
            last = e
        time.sleep(1.5 * (attempt + 1))
    raise RuntimeError(f'fallback page fetch failed ({url}): {last}')


def _download(session, url: str, dest: Path, referer: str) -> Path:
    import io
    from PIL import Image
    last = None
    # The fallback CDN occasionally answers 500 under burst load; retry patiently with backoff.
    for attempt in range(7):
        try:
            r = session.get(url, timeout=90, headers={'user-agent': UA, 'referer': referer})
            r.raise_for_status()
            im = Image.open(io.BytesIO(r.content))
            im.load()
            if im.width < 64 or im.height < 64:
                raise RuntimeError(f'tiny image {im.size}')
            dest.parent.mkdir(parents=True, exist_ok=True)
            tmp = dest.with_suffix(dest.suffix + '.tmp')
            tmp.write_bytes(r.content)
            tmp.replace(dest)
            return dest
        except Exception as e:  # noqa: BLE001
            last = e
            time.sleep(min(20.0, 1.5 * (attempt + 1) * (attempt + 1)))
    raise RuntimeError(f'fallback image download failed ({url}): {last}')


def run_alt_extract(series: Series, paths: Paths, key: str, kuru: Kuru, tag: str = 'E') -> dict:
    """Fetch the chapter from the configured fallback provider, OCR bands, write extract.json."""
    import io

    import requests
    from PIL import Image

    fb = series.data.get('fallback') or {}
    provider = str(fb.get('provider') or '').lower()
    if provider != 'manhwa18':
        raise RuntimeError(f'unsupported fallback provider: {provider or "(none)"}')
    work = paths.ch(key)
    raw_dir = work / 'raw'
    raw_dir.mkdir(parents=True, exist_ok=True)
    (work / 'kumo').mkdir(parents=True, exist_ok=True)
    t0 = time.time()
    session = requests.Session()
    referer = str(fb.get('referer') or 'https://manhwa18.cc/')
    urls = _fetch_manhwa18_urls(fb, key, session)
    log(tag, f'ch{key}: fallback {provider}: {len(urls)} long page(s)')
    # Download originals to a scratch folder, then split tall strips into short slices.
    orig_dir = raw_dir / '_alt_src'
    orig_dir.mkdir(parents=True, exist_ok=True)
    orig_paths: list[Path | None] = [None] * len(urls)
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as ex:
        futs = {ex.submit(_download, session, u, orig_dir / f'{i + 1:03d}.img', referer): i
                for i, u in enumerate(urls)}
        for f in concurrent.futures.as_completed(futs):
            i = futs[f]
            orig_paths[i] = f.result()
    slice_h = int(fb.get('slice_height', 1500))
    raw_files: list[str] = []
    dims: list[list[int]] = []
    slice_urls: list[str] = []
    n = 0
    for i, p in enumerate(orig_paths):
        assert p is not None
        im = Image.open(p).convert('RGB')
        w, h = im.size
        if h <= slice_h * 2:
            pieces = [(0, h)]
        else:
            pieces = [(y, min(h, y + slice_h)) for y in range(0, h, slice_h)]
        for y0, y1 in pieces:
            n += 1
            rel = f'raw/{n:03d}.jpg'
            dst = work / rel
            piece = im.crop((0, y0, w, y1))
            piece.save(dst, 'JPEG', quality=92, subsampling=0)
            raw_files.append(rel)
            dims.append([int(piece.width), int(piece.height)])
            slice_urls.append(urls[i])
    # remove scratch originals
    for p in orig_paths:
        try:
            if p:
                p.unlink(missing_ok=True)
        except OSError:
            pass
    try:
        orig_dir.rmdir()
    except OSError:
        pass

    # --- same band layout/OCR as extract_comic.py slices mode -----------------------------
    W = max(int(w) for w, _ in dims)
    heights_s = [int(round(h * (W / float(w)))) for w, h in dims]
    yoff = [0]
    for h in heights_s:
        yoff.append(yoff[-1] + h)
    total_h = yoff[-1]
    ex_cfg = series.extraction
    band_h = int(os.environ.get('KUMO_OCR_BAND_HEIGHT') or ex_cfg.get('ocr_band_height', 8500))
    step = int(os.environ.get('KUMO_OCR_BAND_STEP') or ex_cfg.get('ocr_band_step', 5500))
    if total_h <= band_h:
        bands = [(0, total_h)]
    else:
        starts = list(range(0, total_h - band_h + 1, step)) or [0]
        if starts[-1] != total_h - band_h:
            starts.append(total_h - band_h)
        starts = sorted(set(starts))
        bands = [(s, min(total_h, s + band_h)) for s in starts]
        alt_h = max(3500, min(band_h, int(band_h * 0.62)))
        for extra in ((0, min(total_h, alt_h)), (max(0, total_h - alt_h), total_h)):
            if extra not in bands:
                bands.append(extra)

    def build_band(y0: int, y1: int) -> bytes:
        bh = y1 - y0
        canvas = Image.new('RGB', (W, bh), (255, 255, 255))
        for si, rel in enumerate(raw_files):
            hs = heights_s[si]
            if yoff[si + 1] <= y0 or yoff[si] >= y1:
                continue
            im = Image.open(work / rel).convert('RGB')
            if im.width != W:
                im = im.resize((W, int(round(im.height * W / im.width))), Image.LANCZOS)
            if im.height != hs:
                if im.height > hs:
                    im = im.crop((0, 0, W, hs))
                else:
                    pad = Image.new('RGB', (W, hs), (255, 255, 255))
                    pad.paste(im, (0, 0))
                    im = pad
            top = max(0, y0 - yoff[si])
            bot = min(hs, y1 - yoff[si])
            if bot <= top:
                continue
            canvas.paste(im.crop((0, top, W, bot)), (0, yoff[si] + top - y0))
        buf = io.BytesIO()
        canvas.save(buf, 'JPEG', quality=88, subsampling=2)
        return buf.getvalue()

    band_imgs = []
    for bi, (y0, y1) in enumerate(bands):
        jpeg = build_band(y0, y1)
        band_imgs.append((bi, y0, y1, y1 - y0, jpeg))
    log(tag, f'ch{key}: fallback {len(band_imgs)} OCR band(s) from {len(dims)} slice(s) (W={W}, H={total_h})')

    conc_ocr = int(os.environ.get('KUMO_OCR_CONCURRENCY') or ex_cfg.get('ocr_concurrency', 4))
    if not vlm_ocr.enabled():
        kuru.login()

    vlm_env = load_env(series.base)

    def ocr_band(bi, y0, bh, jpeg):
        if vlm_ocr.enabled():
            d = vlm_ocr.vlm_ocr(jpeg, W, bh, env=vlm_env, logger=lambda m: log(tag, f'ch{key}: {m}'))
        else:
            d = kuru.pctr(series.source, series.source_id, None, 0, bh, timeout=150, img_jpeg=jpeg, h=bh)
        items = []
        for it in (d.get('items') or []):
            if not isinstance(it, dict):
                continue
            b = it.get('b') or it.get('tb')
            tb = it.get('tb') or b
            if not isinstance(b, list) or len(b) != 4:
                continue
            b = [float(x) for x in b]
            tb = [float(x) for x in tb]
            edge = (b[1] <= y0 + 2 or b[3] >= y0 + bh - 2 or tb[1] <= y0 + 2 or tb[3] >= y0 + bh - 2)
            items.append({
                'k': it.get('k') or 'bubble', 's': it.get('s') or '', 't': it.get('t') or '',
                'b': [b[0], b[1] + y0, b[2], b[3] + y0],
                'tb': [tb[0], tb[1] + y0, tb[2], tb[3] + y0],
                'edge_cut': bool(edge),
            })
        return bi, y0, y0 + bh, bh, items

    ocr_bands: list[dict] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=conc_ocr) as ex:
        futs = {ex.submit(ocr_band, bi, y0, bh, jpeg): bi for bi, y0, y1, bh, jpeg in band_imgs}
        res_map = {}
        done = 0
        for f in concurrent.futures.as_completed(futs):
            bi, y0, y1, bh, items = f.result()
            res_map[bi] = {'band': bi, 'y0': y0, 'y1': y1, 'w': W, 'h': bh, 'items': items}
            done += 1
            log(tag, f'ch{key}: fallback OCR band {done}/{len(band_imgs)} (y={y0}-{y1}, {len(items)} items)')
        ocr_bands = [res_map[i] for i in range(len(band_imgs))]
    ocr_results = [{'page': i + 1, 'url': slice_urls[i], 'raw': raw_files[i], 'w': dims[i][0],
                    'h': dims[i][1], 'items': []} for i in range(len(dims))]
    data = {
        'schema': 2,
        'series': series.id,
        'chapter': key,
        'chapter_id': f'alt:{provider}:{key}',
        'chapter_label': f'Chapter {key}',
        'source': series.source,
        'source_id': series.source_id,
        'alt_source': {'provider': provider, 'pages': urls, 'referer': referer},
        'mode': 'slices',
        'pages': slice_urls,
        'dims': dims,
        'raw_files': raw_files,
        'ocr': ocr_results,
        'ocr_bands': ocr_bands,
        'slices_meta': {'W': W, 'heights': heights_s, 'yoff': yoff, 'total_h': total_h,
                        'bands': len(bands), 'raw_dims': dims},
        'done': True,
        'at': now_iso(),
        'seconds': round(time.time() - t0, 1),
    }
    write_json_atomic(work / 'extract.json', data)
    write_json_atomic(work / 'extract.ok', {'chapter': key, 'at': now_iso(), 'mode': 'slices', 'alt': provider})
    n_items = sum(len(b['items']) for b in ocr_bands)
    log(tag, f'ch{key}: fallback extraction done in {time.time() - t0:.1f}s ({n_items} raw band items)')
    return data
