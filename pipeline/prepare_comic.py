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
from filters import (LATIN_WORD_RE, box_of, clean_text, combine_text, is_system_item, overlap_ratio,
                     should_skip)


def kind_for(text: str, k: str) -> str:
    if is_system_item(text, k):
        return 'system'
    if k == 'freespeech':
        return 'free'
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
        k_skip = 'bubble' if k == 'freespeech' else k
        why = should_skip(s, k_skip, {'k': k_skip, 's': s}, tuple(box), page_h)
        if why:
            stats[why] = stats.get(why, 0) + 1
            continue
        kind = kind_for(s, k)
        kept.append({'k': k, 's': s, 'box': [float(x) for x in box], 'type': kind,
                     'system': is_system_item(s, k_skip)})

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
        k = ('bubble' if any(x['k'] == 'bubble' for x in full)
             else ('freespeech' if any(x['k'] == 'freespeech' for x in full) else 'free'))
        out.append({'k': k, 's': best_text, 'box': best_box,
                    'type': kind_for(best_text, k), 'system': is_system_item(best_text, k)})
    out.sort(key=lambda x: (round(x['box'][1], 1), round(x['box'][0], 1)))
    return out, stats



def _box_light_stats(im, box) -> tuple[float, float, float]:
    """(median, dark_fraction, light_fraction) of a box interior sampled on a 16x16 grid.
    Dark panels with white lettering have a substantial dark fraction even when the white text
    occupies much of the tight text box; black text on white paper has dark_fraction < 0.2."""
    W, H = im.size
    x0 = max(0, int(box[0])); y0 = max(0, int(box[1]))
    x1 = min(W, int(box[2])); y1 = min(H, int(box[3]))
    if x1 - x0 < 3 or y1 - y0 < 3:
        return 0.0, 1.0, 0.0
    # sample the inner 78% to avoid the outline/adjacent art
    mx = (x1 - x0) * 0.11
    my = (y1 - y0) * 0.11
    xa, xb = int(x0 + mx), int(x1 - mx)
    ya, yb = int(y0 + my), int(y1 - my)
    if xb <= xa or yb <= ya:
        xa, xb, ya, yb = x0, x1, y0, y1
    thumb = im.crop((xa, ya, xb, yb)).convert('L').resize((16, 16))
    vals = sorted(thumb.tobytes())
    n = max(1, len(vals))
    med = float(vals[len(vals) // 2])
    dark = sum(1 for v in vals if v < 100) / n
    light = sum(1 for v in vals if v > 190) / n
    return med, dark, light


def _paper_luma(im, box) -> float:
    return _box_light_stats(im, box)[0]


def _is_light_box(im, box) -> bool:
    _med, dark, light = _box_light_stats(im, box)
    return dark < 0.20 and light > 0.35


def promote_free_to_bubble(items: list[dict], im, x_scale: float = 1.0, y_off: float = 0.0) -> int:
    """VLM OCR often labels small outlined speech bubbles as 'free'. Treat word-bearing free items on
    light paper backgrounds as speech bubbles so KUMO cleans/typesets them as bubbles instead of
    dropping them (free-caps/size) or drawing a narration plate. Dark floating text stays narration."""
    n = 0
    for it in items:
        if (it.get('k') or 'bubble') == 'bubble':
            continue
        s = clean_text(it.get('s', ''))
        if not LATIN_WORD_RE.search(s):
            continue
        b = it.get('box') or []
        if len(b) != 4:
            continue
        ib = [b[0] * x_scale, (b[1] - y_off), b[2] * x_scale, (b[3] - y_off)]
        if _is_light_box(im, ib):
            it['k'] = 'freespeech'
            n += 1
    return n


def _otsu_threshold(gray) -> int:
    import numpy as np
    hist = np.bincount(gray.ravel(), minlength=256).astype(np.float64)
    total = float(gray.size)
    sum_all = float(np.dot(np.arange(256, dtype=np.float64), hist))
    w_b = 0.0
    sum_b = 0.0
    max_var = -1.0
    thr = 170
    for t in range(256):
        w_b += hist[t]
        if w_b <= 0:
            continue
        w_f = total - w_b
        if w_f <= 0:
            break
        sum_b += t * hist[t]
        m_b = sum_b / w_b
        m_f = (sum_all - sum_b) / w_f
        var = w_b * w_f * (m_b - m_f) ** 2
        if var > max_var:
            max_var = var
            thr = t
    return int(max(125, min(205, thr)))


def _paper_components(gray):
    """Connected components of paper-like pixels after sealing thin outlines (dark 3x3 dilation).
    Returns (labels int32 HxW, stats cid -> [x0, y0, x1, y1, area]). Pure numpy run-length union-find."""
    import numpy as np
    H, W = gray.shape
    thr = _otsu_threshold(gray)
    dark = gray <= thr
    d = dark.copy()
    d[1:, :] |= dark[:-1, :]
    d[:-1, :] |= dark[1:, :]
    d[:, 1:] |= dark[:, :-1]
    d[:, :-1] |= dark[:, 1:]
    d2 = d.copy()
    d2[1:, 1:] |= d[:-1, :-1]
    d2[1:, :-1] |= d[:-1, 1:]
    d2[:-1, 1:] |= d[1:, :-1]
    d2[:-1, :-1] |= d[1:, 1:]
    paper = ~d2
    parent: list[int] = []

    def find(a: int) -> int:
        while parent[a] != a:
            parent[a] = parent[parent[a]]
            a = parent[a]
        return a

    def union(a: int, b: int) -> None:
        ra, rb = find(a), find(b)
        if ra != rb:
            parent[rb] = ra

    runs = []
    prev = []
    for y in range(H):
        row = paper[y]
        if not row.any():
            prev = []
            continue
        diff = np.diff(row.astype(np.int8))
        starts = list(np.flatnonzero(diff == 1) + 1)
        ends = list(np.flatnonzero(diff == -1) + 1)
        if row[0]:
            starts.insert(0, 0)
        if row[-1]:
            ends.append(W)
        cur = []
        pi = 0
        for x0, x1 in zip(starts, ends):
            rid = len(parent)
            parent.append(rid)
            while pi < len(prev) and prev[pi][1] <= x0:
                pi += 1
            pj = pi
            while pj < len(prev) and prev[pj][0] < x1:
                union(rid, prev[pj][2])
                pj += 1
            cur.append((x0, x1, rid))
            runs.append((y, x0, x1, rid))
        prev = cur
    roots: dict[int, int] = {}
    labels = np.zeros((H, W), dtype=np.int32)
    stats: dict[int, list[int]] = {}
    for y, x0, x1, rid in runs:
        r = find(rid)
        cid = roots.get(r)
        if cid is None:
            cid = len(roots) + 1
            roots[r] = cid
        labels[y, x0:x1] = cid
        st = stats.get(cid)
        if st is None:
            stats[cid] = [x0, y, x1, y + 1, x1 - x0]
        else:
            if x0 < st[0]:
                st[0] = x0
            if x1 > st[2]:
                st[2] = x1
            if y + 1 > st[3]:
                st[3] = y + 1
            st[4] += x1 - x0
    return labels, stats


def snap_and_promote(items: list[dict], im) -> int:
    """Snap VLM bubble boxes to the actual enclosed paper region of the speech bubble.

    Vision models often return a text-area box shifted towards one corner of a bubble; centring
    Persian text in such a box pushes it across the bubble outline. We segment light paper regions
    enclosed by dark ink, match each word-bearing OCR item to the best overlapping bubble component
    and use the component's body bounding box (tail trimmed). Word-bearing free/floating text on
    light paper is promoted to a bubble with breathing room; dark floating text stays narration.
    """
    try:
        import numpy as np
    except Exception:  # pragma: no cover - numpy is present in production helpers
        return promote_free_to_bubble(items, im)
    gray = np.asarray(im.convert('L'))
    H, W = gray.shape
    labels, stats = _paper_components(gray)
    page_area = W * H
    changed = 0
    for it in items:
        txt = clean_text(it.get('s', ''))
        if not txt or not LATIN_WORD_RE.search(txt):
            continue
        box = it.get('box') or []
        if len(box) != 4:
            continue
        x0 = max(0, int(box[0]))
        y0 = max(0, int(box[1]))
        x1 = min(W, int(box[2]))
        y1 = min(H, int(box[3]))
        if x1 - x0 < 2 or y1 - y0 < 2:
            continue
        # Long explanatory text blocks / synopsis boxes misclassified as free text: keep their
        # rectangular box and use rectangle fitting; snapping them into the inscribed ellipse of a
        # merged white region shrinks the type to unreadable sizes.
        if (it.get('k') or 'bubble') != 'bubble' and len(txt) >= 120 and _is_light_box(im, (x0, y0, x1, y1)):
            padx = (x1 - x0) * 0.04
            pady = (y1 - y0) * 0.04
            it['k'] = 'freespeech'
            it['box'] = [max(0.0, x0 - padx), max(0.0, y0 - pady),
                         min(float(W), x1 + padx), min(float(H), y1 + pady)]
            changed += 1
            continue
        box_area = (x1 - x0) * (y1 - y0)
        sub = labels[y0:y1, x0:x1]
        vals, cnts = np.unique(sub[sub > 0], return_counts=True)
        best = None
        for v, c in zip(vals, cnts):
            c = int(c)
            st = stats.get(int(v))
            if not st:
                continue
            cx0, cy0, cx1, cy1, area = st
            cw, ch = cx1 - cx0, cy1 - cy0
            if area < 120 or area > 0.15 * page_area:
                continue
            if cw * ch > 2.6 * box_area or cw * ch < 0.15 * box_area:
                continue
            # Free text items (titles, captions, floating lines) only snap when the component
            # genuinely encloses most of the box; otherwise a nearby white shape (building,
            # highlight) can hijack the box and leave part of the original English exposed.
            min_cover = 0.30 if (it.get('k') or 'bubble') != 'bubble' else 0.10
            if c < max(30, min_cover * box_area):
                continue
            if best is None or c > best[0]:
                best = (c, int(v), cx0, cy0, cx1, cy1)
        if best is not None:
            _c, cid, cx0, cy0, cx1, cy1 = best
            m = labels[cy0:cy1, cx0:cx1] == cid
            rowspan = m.sum(axis=1)
            colspan = m.sum(axis=0)
            mr = int(rowspan.max()) if rowspan.size else 0
            mc = int(colspan.max()) if colspan.size else 0
            if mr and mc:
                ys = np.flatnonzero(rowspan >= 0.15 * mr)
                xs = np.flatnonzero(colspan >= 0.15 * mc)
                bx0 = cx0 + int(xs[0])
                bx1 = cx0 + int(xs[-1]) + 1
                by0 = cy0 + int(ys[0])
                by1 = cy0 + int(ys[-1]) + 1
            else:
                bx0, by0, bx1, by1 = cx0, cy0, cx1, cy1
            # Rectangular white caption/list/title boxes fill their bounding box almost fully,
            # unlike oval speech bubbles. Render those with rectangle text fitting (kind "free")
            # instead of the inscribed-ellipse fit meant for bubbles.
            rectangular = False
            rows_idx = np.flatnonzero(m.any(axis=1))
            cols_idx = np.flatnonzero(m.any(axis=0))
            if rows_idx.size and cols_idx.size:
                rw = np.array([np.ptp(np.flatnonzero(m[y])) + 1 for y in rows_idx], dtype=np.float32)
                chs = np.array([np.ptp(np.flatnonzero(m[:, x])) + 1 for x in cols_idx], dtype=np.float32)
                row_full = float((rw >= 0.85 * rw.max()).mean())
                col_full = float((chs >= 0.85 * chs.max()).mean())
                rectangular = row_full >= 0.86 and col_full >= 0.86
            bx0 = max(0, bx0 - 2)
            by0 = max(0, by0 - 2)
            bx1 = min(W, bx1 + 2)
            by1 = min(H, by1 + 2)
            it['k'] = 'freespeech' if rectangular else 'bubble'
            it['box'] = [float(bx0), float(by0), float(bx1), float(by1)]
            changed += 1
            continue
        if (it.get('k') or 'bubble') != 'bubble':
            if _is_light_box(im, (x0, y0, x1, y1)):
                padx = (x1 - x0) * 0.18
                pady = (y1 - y0) * 0.18
                it['k'] = 'freespeech'
                it['box'] = [max(0.0, x0 - padx), max(0.0, y0 - pady),
                             min(float(W), x1 + padx), min(float(H), y1 + pady)]
                changed += 1
    return changed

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
        snap_and_promote(raw_items, im)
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
        k = ('bubble' if any(x['k'] == 'bubble' for x in full)
             else ('freespeech' if any(x['k'] == 'freespeech' for x in full) else 'free'))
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
    # map free items back to their source slice image and promote light-paper speech bubbles
    if any((x.get('k') or 'bubble') != 'bubble' for x in clustered):
        slice_imgs = {}
        slice_dims = sm.get('raw_dims') or []
        for x in clustered:
            if (x.get('k') or 'bubble') == 'bubble':
                continue
            cy = (x['box'][1] + x['box'][3]) * 0.5
            si = 0
            while si + 1 < len(yoff) and yoff[si + 1] <= cy:
                si += 1
            if si >= len(ocr_slices):
                continue
            if si not in slice_imgs:
                try:
                    slice_imgs[si] = Image.open(work / ocr_slices[si]['raw']).convert('RGB')
                except Exception:
                    slice_imgs[si] = None
            im_s = slice_imgs.get(si)
            if im_s is None:
                continue
            sw = im_s.width
            k_scale = sw / float(W) if W else 1.0
            ib = [x['box'][0] * k_scale, x['box'][1] - yoff[si],
                  x['box'][2] * k_scale, x['box'][3] - yoff[si]]
            if _is_light_box(im_s, ib) and LATIN_WORD_RE.search(clean_text(x.get('s', ''))):
                x['k'] = 'freespeech'
        for im_s in slice_imgs.values():
            if im_s is not None:
                im_s.close()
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
