#!/usr/bin/env python3
"""Extract a comic/manga/manhwa chapter: download source images and OCR every page/slice via KURU.

Outputs a self-describing `extract.json` + raw images under the series work directory. Both
long-strip pages and pre-sliced short images (Thunderscans-style) are supported; the prepare
step stitches slices and merges bubbles that cross slice seams.
"""
from __future__ import annotations

import argparse
import concurrent.futures
import io
import os
import statistics
import sys
import time
from pathlib import Path

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import vlm_ocr
from alt_source import looks_placeholder, run_alt_extract
from common import Kuru, Paths, direct_enabled, key_from_chapter, load_env, load_series, log, now_iso, write_json_atomic, read_json


def dominant_width(dims: list[tuple[int, int]]) -> int:
    """Most common source width (ties favour the larger width); outliers are scaled to it."""
    from collections import Counter
    counts = Counter(int(w) for w, _ in dims)
    return max(counts, key=lambda w: (counts[w], w))


def guess_ext(url: str, data: bytes | None = None) -> str:
    """Detect extension from magic bytes first (sources often serve PNG/WebP under .jpg URLs)."""
    if data:
        if data[:3] == b'\xff\xd8\xff':
            return '.jpg'
        if data[:4] == b'RIFF' and data[8:12] == b'WEBP':
            return '.webp'
        if data[:8] == b'\x89PNG\r\n\x1a\n':
            return '.png'
    path = url.split('?', 1)[0].lower()
    for e in ('.webp', '.png', '.jpg', '.jpeg'):
        if path.endswith(e):
            return '.jpg' if e == '.jpeg' else e
    return '.jpg'


def download_one(kuru: Kuru, source: str, url: str, dest_stem: Path, timeout: int = 90) -> tuple[Path, int, int]:
    # reuse an existing valid raw download with any of the supported extensions
    for ext in ('.jpg', '.webp', '.png'):
        cand = dest_stem.with_suffix(ext)
        if cand.exists() and cand.stat().st_size > 200:
            try:
                im = Image.open(cand)
                w, h = im.size
                if w >= 16 and h >= 16:
                    real = guess_ext('', cand.read_bytes()[:16])
                    if real != ext:
                        fixed = dest_stem.with_suffix(real)
                        cand.replace(fixed)
                        cand = fixed
                    return cand, w, h
            except Exception:  # noqa: BLE001
                cand.unlink(missing_ok=True)
    data = kuru.img(source, url, timeout=timeout)
    try:
        im = Image.open(io.BytesIO(data))
        w, h = im.size
    except Exception as e:  # noqa: BLE001
        raise RuntimeError(f'image decode failed: {e}')
    if w < 16 or h < 16:
        raise RuntimeError(f'invalid image dims {w}x{h}')
    ext = guess_ext(url, data)
    dest = dest_stem.with_suffix(ext)
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + '.tmp')
    tmp.write_bytes(data)
    tmp.replace(dest)
    return dest, w, h


def ocr_one(kuru: Kuru, source: str, series_id: str, url: str, w: int, h: int, timeout: int = 120) -> dict:
    # one KURU Pro AI call per image (entire image band); slice seams are repaired in prepare
    return kuru.pctr(source, series_id, url, 0, int(h), timeout=timeout)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', default=None)
    ap.add_argument('--chapter', required=True, help='chapter key, e.g. 1 or 175.10')
    ap.add_argument('--force', action='store_true')
    args = ap.parse_args()

    base = None
    series_id = args.series or None
    if not series_id:
        raise SystemExit('--series is required')
    series = load_series(series_id)
    paths = Paths(series)
    key = str(args.chapter).strip()
    work = paths.ch(key)
    extract_json = work / 'extract.json'
    extract_ok = work / 'extract.ok'
    if extract_json.exists() and extract_ok.exists() and not args.force:
        d = read_json(extract_json, {}) or {}
        if d.get('done') and d.get('chapter') == key:
            log('E', f'ch{key}: extraction already done')
            return

    env = load_env(series.base)
    direct_only = vlm_ocr.enabled() and direct_enabled(series.source)
    # keep a minimal .env next to the work if a remote worker copied scripts without secrets
    if not direct_only and (not env.get('KUMO_SITE_USER') or not env.get('KUMO_SITE_PASS')):
        raise SystemExit('KUMO_SITE_USER / KUMO_SITE_PASS missing in .env')
    kuru = Kuru(env)

    raw_dir = work / 'raw'
    raw_dir.mkdir(parents=True, exist_ok=True)
    (work / 'kumo').mkdir(parents=True, exist_ok=True)

    t0 = time.time()
    chs = kuru.chapters(series.source, series.source_id)
    ch = next((c for c in chs if key_from_chapter(c) == key), None)
    if not ch:
        # tolerate numeric lookups (e.g. 175.1 for label 175.10) only when unambiguous
        cands = [c for c in chs if str(c.get('num')) == key]
        if len(cands) == 1:
            ch = cands[0]
    if not ch:
        raise SystemExit(f'chapter {key!r} not found for {series.id} on {series.source}/{series.source_id}')
    cid = ch['id']
    pages = kuru.chapter_pages(series.source, cid)
    if not pages:
        raise SystemExit(f'no pages for ch{key} ({cid})')

    log('E', f'ch{key}: {len(pages)} source page(s)')
    conc_dl = int(series.extraction.get('download_concurrency', 6))
    raw_files: list[str] = []
    dims: list[list[int]] = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=conc_dl) as ex:
        futs = {}
        for i, url in enumerate(pages):
            stem = raw_dir / f'{i + 1:03d}'
            futs[ex.submit(download_one, kuru, series.source, url, stem)] = i
        results = [None] * len(pages)
        dl_error = None
        skipped_pages = []
        for f in concurrent.futures.as_completed(futs):
            i = futs[f]
            try:
                p, w, h = f.result()
            except Exception as e:  # noqa: BLE001
                msg = str(e)
                # Spacer/divider/tiny placeholder source images (e.g. an 800x15 strip) are not
                # story pages: skip a few of them instead of failing the whole chapter.
                if len(pages) > 3 and ('invalid image dims' in msg or 'tiny image' in msg):
                    skipped_pages.append((i + 1, msg[:80]))
                    results[i] = None
                    continue
                dl_error = f'page {i + 1} download failed: {e}'
                continue
            results[i] = (p, w, h)
        if skipped_pages:
            log('E', f'ch{key}: skipped {len(skipped_pages)} tiny/invalid source page(s): {skipped_pages[:3]}')
        if dl_error:
            # A single dead/1x1/corrupt source page must not kill the whole chapter: when the
            # series defines a fallback provider, transparently extract the real chapter there.
            if series.data.get('fallback'):
                log('E', f'ch{key}: primary source failed ({dl_error}) — using fallback source')
                for fn in ('extract.json', 'extract.ok'):
                    try:
                        (work / fn).unlink()
                    except FileNotFoundError:
                        pass
                run_alt_extract(series, paths, key, kuru, tag='E')
                return
            raise SystemExit(f'ch{key}: {dl_error}')
        pages = [u for i, u in enumerate(pages) if results[i] is not None]
        for i, res in enumerate(results):
            if res is None:
                continue
            p, w, h = res
            raw_files.append(str(p.relative_to(work)))
            dims.append([w, h])
        if not dims:
            raise SystemExit(f'ch{key}: no valid source pages downloaded')
    log('E', f'ch{key}: downloaded {len(dims)} image(s) in {time.time()-t0:.1f}s')

    heights = [h for _, h in dims]
    med_h = statistics.median(heights)
    mode_cfg = str(series.extraction.get('mode', 'auto')).lower()
    if mode_cfg in ('slices', 'full'):
        mode = mode_cfg
    else:
        mode = 'slices' if (len(dims) >= 20 and med_h <= 2800 and max(heights) <= 3600) else 'full'
    log('E', f'ch{key}: layout={mode} (median page height {med_h:.0f}px)')

    # OCR every image/slice
    conc_ocr = int(os.environ.get('KUMO_OCR_CONCURRENCY') or series.extraction.get('ocr_concurrency', 4))
    # ensure logged in once before parallel KURU requests (direct/VLM mode needs no KURU login)
    if not vlm_ocr.enabled() and not direct_only:
        kuru.login()
    t_ocr = time.time()
    ocr_results: list[dict] = []
    ocr_bands: list[dict] = []
    slices_meta = None
    if mode == 'slices':
        # Stitch slices into overlapping bands locally and OCR each band inline via /api/pctr
        # (img data URL).  This avoids thousands of tiny slice OCR calls and keeps bubbles
        # that cross slice seams whole.
        # Use the dominant source width so a single wide credit/banner page cannot upscale
        # every strip in a webtoon chapter (which would inflate OCR bands and output PDFs).
        W = dominant_width(dims)
        scaled = []
        heights_s = []
        for i, (w, h) in enumerate(dims):
            scale = W / float(w)
            hs = int(round(h * scale))
            scaled.append((raw_files[i], w, h, scale, hs))
            heights_s.append(hs)
        yoff = [0]
        for h in heights_s:
            yoff.append(yoff[-1] + h)
        total_h = yoff[-1]
        band_h = int(os.environ.get('KUMO_OCR_BAND_HEIGHT') or series.extraction.get('ocr_band_height', 8500))
        step = int(os.environ.get('KUMO_OCR_BAND_STEP') or series.extraction.get('ocr_band_step', 5500))
        if total_h <= band_h:
            bands = [(0, total_h)]
        else:
            starts = list(range(0, total_h - band_h + 1, step))
            if not starts:
                starts = [0]
            if starts[-1] != total_h - band_h:
                starts.append(total_h - band_h)
            starts = sorted(set(starts))
            bands = [(s, min(total_h, s + band_h)) for s in starts]
            # extra alternate top/bottom bands with a different height so bubbles near the
            # chapter's first/last region are read twice and OCR slips can be voted out
            alt_h = max(1200, min(band_h, int(band_h * 0.62)))
            for extra in ((0, min(total_h, alt_h)), (max(0, total_h - alt_h), total_h)):
                if extra not in bands:
                    bands.append(extra)
        work = paths.ch(key)

        def build_band(y0: int, y1: int) -> bytes:
            bh = y1 - y0
            canvas = Image.new('RGB', (W, bh), (255, 255, 255))
            for si, (raw_rel, pw, ph, scale, hs) in enumerate(scaled):
                if yoff[si + 1] <= y0 or yoff[si] >= y1:
                    continue
                im = Image.open(work / raw_rel).convert('RGB')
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
        log('E', f'ch{key}: {len(band_imgs)} OCR band(s) built from {len(dims)} slices (W={W}, H={total_h})')

        def ocr_band(bi, y0, bh, jpeg):
            if vlm_ocr.enabled():
                # extra retries: one flaky band must not throw away the whole chapter's OCR
                d = vlm_ocr.vlm_ocr(jpeg, W, bh, env=env, retries=8,
                                    logger=lambda m: log('E', f'ch{key}: {m}'))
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
                b = [float(x) for x in b]; tb = [float(x) for x in tb]
                edge = (b[1] <= 2 or b[3] >= bh - 2 or tb[1] <= 2 or tb[3] >= bh - 2)
                items.append({
                    'k': it.get('k') or 'bubble', 's': it.get('s') or '', 't': it.get('t') or '',
                    'b': [b[0], b[1] + y0, b[2], b[3] + y0],
                    'tb': [tb[0], tb[1] + y0, tb[2], tb[3] + y0],
                    'edge_cut': bool(edge),
                })
            return items

        # Process every band independently: a single failed band is retried in later rounds
        # instead of aborting the chapter (and leaving orphaned futures running in the pool).
        todo = list(band_imgs)
        res_map: dict[int, dict] = {}
        done = 0
        for rnd in range(1, 5):
            if not todo:
                break
            if rnd > 1:
                log('E', f'ch{key}: retry round {rnd - 1} for {len(todo)} failed OCR band(s)')
                time.sleep(4.0 * (rnd - 1))
            failed = []
            with concurrent.futures.ThreadPoolExecutor(max_workers=conc_ocr) as ex:
                futs = {ex.submit(ocr_band, bi, y0, bh, jpeg): (bi, y0, y1, bh, jpeg)
                        for bi, y0, y1, bh, jpeg in todo}
                for f in concurrent.futures.as_completed(futs):
                    bi, y0, y1, bh, jpeg = futs[f]
                    try:
                        items = f.result()
                    except Exception as e:  # noqa: BLE001
                        log('E', f'ch{key}: OCR band failed (band {bi + 1}/{len(band_imgs)}, y={y0}-{y1}): {str(e)[:140]}')
                        failed.append((bi, y0, y1, bh, jpeg))
                        continue
                    res_map[bi] = {'band': bi, 'y0': y0, 'y1': y1, 'w': W, 'h': bh, 'items': items}
                    done += 1
                    if done % 5 == 0 or done == len(band_imgs):
                        log('E', f'ch{key}: OCR bands {done}/{len(band_imgs)} done')
            todo = failed
        if todo:
            raise SystemExit(f'ch{key}: {len(todo)} OCR band(s) failed after retries')
        ocr_bands = [res_map[i] for i in range(len(band_imgs))]
        ocr_results = [{'page': i + 1, 'url': pages[i], 'raw': raw_files[i], 'w': dims[i][0], 'h': dims[i][1], 'items': []} for i in range(len(pages))]
        slices_meta = {'W': W, 'heights': heights_s, 'yoff': yoff, 'total_h': total_h,
                       'bands': len(bands), 'raw_dims': dims}
        n_items = sum(len(b['items']) for b in ocr_bands)
        log('E', f'ch{key}: OCR done in {time.time()-t_ocr:.1f}s, {n_items} raw band items')
    else:
        def ocr_full_one(i: int) -> dict:
            w, h = dims[i]
            if vlm_ocr.enabled():
                raw_path = work / raw_files[i]
                data = raw_path.read_bytes()
                if raw_path.suffix.lower() not in ('.jpg', '.jpeg'):
                    im = Image.open(raw_path).convert('RGB')
                    buf = io.BytesIO()
                    im.save(buf, 'JPEG', quality=90, subsampling=2)
                    data = buf.getvalue()
                d = vlm_ocr.vlm_ocr(data, w, h, env=env, logger=lambda m: log('E', f'ch{key} p{i + 1}: {m}'))
            else:
                d = ocr_one(kuru, series.source, series.source_id, pages[i], w, h)
            return d

        with concurrent.futures.ThreadPoolExecutor(max_workers=conc_ocr) as ex:
            futs = {}
            for i, url in enumerate(pages):
                futs[ex.submit(ocr_full_one, i)] = i
            results = [None] * len(pages)
            done = 0
            for f in concurrent.futures.as_completed(futs):
                i = futs[f]
                try:
                    d = f.result()
                except Exception as e:  # noqa: BLE001
                    raise SystemExit(f'ch{key}: OCR failed for image {i + 1}: {e}')
                items = []
                for it in (d.get('items') or []):
                    if not isinstance(it, dict):
                        continue
                    box = it.get('b') or it.get('tb')
                    if not isinstance(box, list) or len(box) != 4:
                        continue
                    items.append({
                        'k': it.get('k') or 'bubble',
                        's': it.get('s') or '',
                        't': it.get('t') or '',
                        'b': [float(x) for x in box],
                        'tb': [float(x) for x in (it.get('tb') or box)],
                    })
                results[i] = {'page': i + 1, 'url': url, 'raw': raw_files[i], 'w': dims[i][0], 'h': dims[i][1], 'items': items}
                done += 1
                if done % 5 == 0 or done == len(pages):
                    log('E', f'ch{key}: OCR {done}/{len(pages)}')
            ocr_results = results
        log('E', f'ch{key}: OCR done in {time.time()-t_ocr:.1f}s, {sum(len(x["items"]) for x in ocr_results)} raw items')

    # Some sources replace older chapters with ad-placeholder cards ("READ CHAPTER HERE").
    # If configured, transparently pull the real chapter from the fallback provider instead.
    if looks_placeholder(dims, ocr_results, ocr_bands):
        if series.data.get('fallback'):
            log('E', f'ch{key}: placeholder pages detected from {series.source} — using fallback source')
            for fn in ('kumo/translate.done', 'kumo/translate.log', 'kumo/qa.json', 'kumo/qa_blocked.json'):
                p2 = work / fn
                if p2.exists():
                    p2.unlink()
            run_alt_extract(series, paths, key, kuru, tag='E')
            return
        log('E', f'ch{key}: WARNING placeholder pages detected and no fallback configured')

    data = {
        'schema': 2,
        'series': series.id,
        'chapter': key,
        'chapter_id': cid,
        'chapter_label': ch.get('label') or key,
        'source': series.source,
        'source_id': series.source_id,
        'mode': mode,
        'pages': pages,
        'dims': dims,
        'raw_files': raw_files,
        'ocr': ocr_results,
        'ocr_bands': ocr_bands,
        'slices_meta': slices_meta,
        'done': True,
        'at': now_iso(),
        'seconds': round(time.time() - t0, 1),
    }
    write_json_atomic(extract_json, data)
    write_json_atomic(extract_ok, {'chapter': key, 'at': now_iso(), 'mode': mode})
    log('E', f'ch{key}: extraction done in {time.time()-t0:.1f}s ({mode})')


if __name__ == '__main__':
    main()
