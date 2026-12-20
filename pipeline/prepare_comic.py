#!/usr/bin/env python3
"""Prepare KUMO input for a comic/manga/manhwa chapter from `extract.json`.

Handles two layouts transparently:
  * full/long pages: one KUMO page per source image;
  * pre-sliced sources (e.g. Thunderscans): merges OCR bubbles that cross slice seams,
    groups slices into long KUMO pages at clean seams (no bubble is cut), and stitches images.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import Paths, load_env, load_series, log, now_iso, read_json, write_json_atomic
from filters import box_of, clean_text, combine_text, is_system_item, overlap_ratio, should_skip


def kind_for(text: str, k: str) -> str:
    if is_system_item(text, k):
        return 'system'
    return 'speech' if k == 'bubble' else 'narration'


def filter_and_dedupe(raw_items: list[dict], page_h: int = 0, tag: str = '', series_title: str = '') -> tuple[list[dict], dict]:
    """raw_items: [{k,s,box:[x0,y0,x1,y1]}] in page-local px coordinates."""
    stats: dict[str, int] = {}
    kept = []
    title_norm = re.sub(r'[^a-z0-9]+', '', series_title.lower()) if series_title else ''
    for it in raw_items:
        s = clean_text(it.get('s', ''))
        k = it.get('k') or 'bubble'
        box = it['box']
        if title_norm and re.sub(r'[^a-z0-9]+', '', s.lower()) == title_norm:
            stats['title-meta'] = stats.get('title-meta', 0) + 1
            continue
        why = should_skip(s, k, {'k': k, 's': s}, tuple(box), page_h)
        if why:
            stats[why] = stats.get(why, 0) + 1
            continue
        kind = kind_for(s, k)
        kept.append({'k': k, 's': s, 'box': [float(x) for x in box], 'type': kind,
                     'system': is_system_item(s, k)})

    def area(b):
        return max(1.0, (b[2] - b[0]) * (b[3] - b[1]))

    # group overlapping duplicates (same bubble read twice) and keep the most complete copy
    n = len(kept)
    parent = list(range(n))

    def find(a):
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    def union(a, b):
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[rb] = ra

    def norm_key(t: str) -> str:
        return re.sub(r'[^a-z0-9]+', ' ', (t or '').lower()).strip()

    def same_bubble(a: dict, b: dict) -> bool:
        ba, bb = a['box'], b['box']
        if overlap_ratio(ba, bb) > 0.5:
            return True
        # VLM/OCR readings of the same bubble from overlapping bands can be shifted vertically
        # (boxes barely overlap) or differ slightly in size, but keep the same text and share
        # the horizontal span. Merge those, keeping far-apart genuine repeats separate.
        ka, kb = norm_key(a['s']), norm_key(b['s'])
        if not ka or ka != kb:
            return False
        ix = min(ba[2], bb[2]) - max(ba[0], bb[0])
        wa, wb = ba[2] - ba[0], bb[2] - bb[0]
        ha, hb = ba[3] - ba[1], bb[3] - bb[1]
        if ix <= 0.5 * min(wa, wb):
            return False
        gap = max(0.0, max(ba[1], bb[1]) - min(ba[3], bb[3]))
        dy = abs((ba[1] + ba[3]) / 2 - (bb[1] + bb[3]) / 2)
        mh = max(ha, hb)
        if len(ka) >= 6:
            return gap <= 1.3 * mh and dy <= 2.2 * mh
        return gap <= 0.45 * mh and dy <= 0.9 * mh

    for i in range(n):
        for j in range(i + 1, n):
            if same_bubble(kept[i], kept[j]):
                union(i, j)
    groups: dict[int, list[dict]] = {}
    for i, it in enumerate(kept):
        groups.setdefault(find(i), []).append(it)
    out = []
    for grp in groups.values():
        if len(grp) == 1:
            out.append(grp[0])
            continue
        max_area = max(area(x['box']) for x in grp)
        full = [x for x in grp if area(x['box']) >= max_area * 0.55] or grp
        texts: dict[str, list[dict]] = {}
        for x in full:
            texts.setdefault(x['s'], []).append(x)

        def rank(kv):
            key, its = kv
            return (len(its), len(key), max(area(y['box']) for y in its),
                    1 if any(y['k'] == 'bubble' for y in its) else 0)

        best_text, best_items = max(texts.items(), key=rank)
        best_box = max(best_items, key=lambda y: area(y['box']))['box']
        k = 'bubble' if any(x['k'] == 'bubble' for x in full) else 'free'
        out.append({'k': k, 's': best_text, 'box': best_box,
                    'type': kind_for(best_text, k), 'system': is_system_item(best_text, k)})
    out.sort(key=lambda x: (round(x['box'][1], 1), round(x['box'][0], 1)))
    return out, stats


def bbox_norm(box: list[float], w: float, h: float) -> list[float] | None:
    x0 = max(0.0, min(float(w), box[0]))
    x1 = max(0.0, min(float(w), box[2]))
    y0 = max(0.0, min(float(h), box[1]))
    y1 = max(0.0, min(float(h), box[3]))
    if x1 - x0 < 2 or y1 - y0 < 1:
        return None
    return [round(x0 / w * 1000.0, 1), round(y0 / h * 1000.0, 1),
            round(x1 / w * 1000.0, 1), round(y1 / h * 1000.0, 1)]


def prepare_full(series, paths: Paths, key: str, data: dict, inp: Path, kd: Path) -> tuple[int, int, list[dict]]:
    from PIL import Image
    images = []
    bubbles_total = 0
    dims_out = []
    stats_all: dict[str, int] = {}
    work = paths.ch(key)
    for i, ocr in enumerate(data['ocr']):
        raw = work / ocr['raw']
        im = Image.open(raw)
        w, h = im.size
        raw_items = []
        for it in ocr.get('items', []):
            box = box_of(it)
            if not box:
                continue
            raw_items.append({'k': it.get('k') or 'bubble', 's': it.get('s', ''),
                              'box': [box[0], box[1], box[2], box[3]]})
        kept, st = filter_and_dedupe(raw_items, page_h=int(h), tag=f'p{i + 1}', series_title=series.title_en)
        for k, v in st.items():
            stats_all[k] = stats_all.get(k, 0) + v
        stem = f'{i + 1:03d}'
        # Extension MUST match the real image encoding: KUMO decodes by extension, while some
        # sources serve PNG/WebP bytes under .jpg URLs (Pillow sniffs, the Rust decoder does not).
        fmt = (im.format or '').upper()
        ext = {'JPEG': '.jpg', 'PNG': '.png', 'WEBP': '.webp'}.get(fmt)
        if ext:
            dst = inp / f'{stem}{ext}'
            shutil.copy2(raw, dst)
        else:
            dst = inp / f'{stem}.jpg'
            im.convert('RGB').save(dst, 'JPEG', quality=95, subsampling=0)
        # validate the written input image is decodable by a strict decoder
        with open(dst, 'rb') as fh:
            head = fh.read(12)
        ok_magic = ((dst.suffix == '.jpg' and head[:3] == b'\xff\xd8\xff')
                    or (dst.suffix == '.png' and head[:8] == b'\x89PNG\r\n\x1a\n')
                    or (dst.suffix == '.webp' and head[:4] == b'RIFF' and head[8:12] == b'WEBP'))
        if not ok_magic:
            raise RuntimeError(f'input image {dst.name} magic/extension mismatch after prepare')
        bubbles = []
        for b in kept:
            nb = bbox_norm(b['box'], w, h)
            if not nb:
                continue
            bubbles.append({'type': b['type'], 'text': b['s'], 'bbox': nb})
        write_json_atomic(inp / f'{stem}.json', {'bubbles': bubbles})
        images.append(dst.name)
        dims_out.append([int(w), int(h)])
        bubbles_total += len(bubbles)
    return len(images), bubbles_total, {'images': images, 'dims': dims_out, 'skipped': stats_all}


def cluster_band_items(items: list[dict]) -> list[dict]:
    """Merge overlapping OCR readings from overlapping bands; prefer non-edge-cut, complete readings."""
    n = len(items)
    parent = list(range(n))

    def find(a):
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    def union(a, b):
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[rb] = ra

    for i in range(n):
        for j in range(i + 1, n):
            if overlap_ratio(items[i]['box'], items[j]['box']) > 0.5:
                union(i, j)
    groups: dict[int, list[dict]] = {}
    for i, it in enumerate(items):
        groups.setdefault(find(i), []).append(it)

    def area(b):
        return max(1.0, (b[2] - b[0]) * (b[3] - b[1]))

    out = []
    for grp in groups.values():
        if len(grp) == 1:
            out.append(grp[0])
            continue
        non_edge = [x for x in grp if not x.get('edge_cut')]
        pool = non_edge or grp
        max_area = max(area(x['box']) for x in pool)
        full = [x for x in pool if area(x['box']) >= max_area * 0.55] or pool
        texts: dict[str, list[dict]] = {}
        for x in full:
            texts.setdefault(x['s'], []).append(x)

        def rank(kv):
            key, its = kv
            return (len(its), len(key), max(area(y['box']) for y in its),
                    1 if any(y['k'] == 'bubble' for y in its) else 0)

        best_text, best_items = max(texts.items(), key=rank)
        best_box = max(best_items, key=lambda y: area(y['box']))['box']
        k = 'bubble' if any(x['k'] == 'bubble' for x in full) else 'free'
        out.append({'k': k, 's': best_text, 'box': [float(v) for v in best_box], 'edge_cut': False})
    return out


def prepare_slices(series, paths: Paths, key: str, data: dict, inp: Path, kd: Path) -> tuple[int, int, dict]:
    from PIL import Image
    ocr_slices = data['ocr']
    n = len(ocr_slices)
    sm = data.get('slices_meta') or {}
    if not sm:
        raise RuntimeError('slices_meta missing in extract.json (re-run extraction)')
    W = int(sm['W'])
    heights = [int(x) for x in sm['heights']]
    yoff = [int(x) for x in sm['yoff']]
    bands = data.get('ocr_bands') or []
    raw_items = []
    for band in bands:
        for it in band.get('items', []):
            box = box_of(it)
            if not box:
                continue
            raw_items.append({
                'k': it.get('k') or 'bubble',
                's': it.get('s', ''),
                'box': [float(box[0]), float(box[1]), float(box[2]), float(box[3])],
                'edge_cut': bool(it.get('edge_cut')),
            })
    clustered = cluster_band_items(raw_items)
    kept, stats = filter_and_dedupe(
        [{'k': x['k'], 's': x['s'], 'box': x['box']} for x in clustered], page_h=0, tag=key, series_title=series.title_en)

    # --- choose clean seams (no kept bubble touches or crosses a slice boundary) ----------
    clean = [True] * (n - 1)
    for it in kept:
        y0, y1 = it['box'][1], it['box'][3]
        for k in range(n - 1):
            seam = yoff[k + 1]
            if y0 <= seam + 2.5 and y1 >= seam - 2.5:
                clean[k] = False
    max_h = int(series.extraction.get('max_page_height', 10500))
    candidates = [k for k in range(n - 1) if clean[k]] + [n - 1]
    groups = []
    s = 0
    while s < n:
        best = None
        for e in candidates:
            if e < s:
                continue
            if yoff[e + 1] - yoff[s] <= max_h:
                best = e
        if best is None:
            best = next((e for e in candidates if e >= s), n - 1)
        groups.append((s, best))
        s = best + 1

    # --- stitch group images + write sidecars ---------------------------------------------
    work = paths.ch(key)
    images = []
    dims_out = []
    bubbles_total = 0
    page_no = 0
    ungrouped = 0
    for gs, ge in groups:
        page_no += 1
        y_base = yoff[gs]
        h_grp = yoff[ge + 1] - yoff[gs]
        canvas = Image.new('RGB', (W, h_grp), (255, 255, 255))
        for si in range(gs, ge + 1):
            raw = work / ocr_slices[si]['raw']
            im = Image.open(raw).convert('RGB')
            if im.width != W:
                im = im.resize((W, int(round(im.height * W / im.width))), Image.LANCZOS)
            if im.height != heights[si]:
                if im.height > heights[si]:
                    im = im.crop((0, 0, W, heights[si]))
                else:
                    pad = Image.new('RGB', (W, heights[si]), (255, 255, 255))
                    pad.paste(im, (0, 0))
                    im = pad
            canvas.paste(im, (0, yoff[si] - y_base))
        stem = f'{page_no:03d}'
        dst = inp / f'{stem}.jpg'
        canvas.save(dst, 'JPEG', quality=93, subsampling=0)
        bubbles = []
        for it in kept:
            x0, y0, x1, y1 = it['box']
            cy = (y0 + y1) / 2.0
            if not (y_base <= cy <= yoff[ge + 1]):
                continue
            nb = bbox_norm([x0, y0 - y_base, x1, y1 - y_base], W, h_grp)
            if not nb:
                continue
            bubbles.append({'type': it['type'], 'text': it['s'], 'bbox': nb})
        write_json_atomic(inp / f'{stem}.json', {'bubbles': bubbles})
        images.append(dst.name)
        dims_out.append([int(W), int(h_grp)])
        bubbles_total += len(bubbles)
    # sanity: every kept bubble must land in exactly one group
    placed = 0
    for gs, ge in groups:
        yb, ye = yoff[gs], yoff[ge + 1]
        for it in kept:
            cy = (it['box'][1] + it['box'][3]) / 2.0
            if yb <= cy <= ye:
                placed += 1
    if placed != len(kept):
        ungrouped = len(kept) - placed
    return len(images), bubbles_total, {'images': images, 'dims': dims_out, 'skipped': stats,
                                        'source_pages': n, 'groups': len(groups),
                                        'band_items': len(raw_items), 'clustered': len(clustered),
                                        'kept': len(kept), 'ungrouped': ungrouped}

def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--chapter', required=True)
    ap.add_argument('--force', action='store_true')
    args = ap.parse_args()
    series = load_series(args.series)
    paths = Paths(series)
    key = str(args.chapter).strip()
    work = paths.ch(key)
    kd = paths.kumo(key)
    inp = paths.inp(key)
    extract_json = work / 'extract.json'
    prepare_json = kd / 'prepare.json'
    prepare_ok = kd / 'prepare.ok'
    if prepare_json.exists() and prepare_ok.exists() and not args.force:
        meta = read_json(prepare_json, {}) or {}
        if meta.get('chapter') == key and all((inp / x).exists() for x in (meta.get('images') or [])):
            log('P', f'ch{key}: already prepared')
            return
    data = read_json(extract_json, None)
    if not data or not data.get('done'):
        raise SystemExit(f'ch{key}: extract.json missing or incomplete')
    if inp.exists():
        shutil.rmtree(inp)
    inp.mkdir(parents=True, exist_ok=True)
    for fn in ('prepare.ok', 'prepare.json', 'qa.json', 'qa_blocked.json', 'prepare_failed.json'):
        try:
            (kd / fn).unlink()
        except FileNotFoundError:
            pass
    mode = data.get('mode', 'full')
    if mode == 'slices':
        pages, bubbles, info = prepare_slices(series, paths, key, data, inp, kd)
    else:
        pages, bubbles, info = prepare_full(series, paths, key, data, inp, kd)
    if pages == 0:
        raise SystemExit(f'ch{key}: prepare produced no pages')
    meta = {
        'schema': 2, 'series': series.id, 'chapter': key, 'source': series.source,
        'source_id': series.source_id, 'mode': mode, 'pages': pages, 'bubbles': bubbles,
        'images': info['images'], 'dims': info['dims'], 'skipped_items': info.get('skipped', {}),
        'source_pages': info.get('source_pages', pages),
        'at': now_iso(),
    }
    write_json_atomic(prepare_json, meta)
    write_json_atomic(prepare_ok, {'chapter': key, 'at': now_iso(), 'pages': pages, 'bubbles': bubbles})
    log('P', f'ch{key}: prepared {pages} page(s) / {bubbles} bubble(s) [{mode}]')


if __name__ == '__main__':
    main()
