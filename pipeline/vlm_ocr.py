#!/usr/bin/env python3
"""Vision-LLM OCR/normalized-box fallback (DeepSeek V4.1 Flash free on tokenrouter).

Used when KURU Pro OCR is unavailable/busy (`KUMO_OCR_BACKEND=vlm`). Takes a stitched band/page
JPEG and returns KURU-compatible OCR items with pixel boxes relative to the image.
"""
from __future__ import annotations

import base64
import io
import json
import os
import re
import time

import requests

DEFAULT_MODEL = 'deepseek/deepseek-v4.1-flash-1214-free'
DEFAULT_BASE = 'https://api.tokenrouter.com/v1'
PROMPT = (
    'You are a precise manga OCR engine. Read ALL printed text blocks on this page that contain '
    'words and carry story or information: '
    '- speech and thought bubbles, including small ones like "HUH?", "?!", short reactions; '
    '- narration and caption boxes, including white-on-black captions; '
    '- chapter title banners/headers such as "CHAPTER 4: GIRL OF STEEL"; '
    '- informational panels, bullet lists, notes, signs and labels with story text; '
    '- bonus/extra strip titles. '
    'Ignore only stylized sound-effect lettering (BAM, WHOOSH, KRAAK), logos, credits and page '
    'numbers. For each block return the tight bounding box of the whole block/box/bubble as '
    '[x0,y0,x1,y1] normalized 0-1000 relative to THIS image, k: "bubble" for outlined '
    'speech/thought bubbles, "box" for rectangular caption/title/list/note blocks, "free" for '
    'text directly over art, and s: exact English text (join lines with spaces, preserve '
    'punctuation, no translation). List each block exactly once top-to-bottom. Return ONLY a JSON '
    'array like [{"b":[100,200,500,380],"k":"bubble","s":"Hello there."}]. No markdown, no commentary.'
)


def enabled() -> bool:
    return str(os.environ.get('KUMO_OCR_BACKEND', '')).strip().lower() in ('vlm', 'vision', 'deepseek')


def _cfg(env: dict | None):
    env = env or {}
    key = env.get('VLM_API_KEY') or os.environ.get('VLM_API_KEY') or env.get('LLM_API_KEY') or os.environ.get('LLM_API_KEY', '')
    base = env.get('VLM_BASE_URL') or os.environ.get('VLM_BASE_URL') or env.get('LLM_BASE_URL') or os.environ.get('LLM_BASE_URL') or DEFAULT_BASE
    model = env.get('VLM_MODEL') or os.environ.get('VLM_MODEL') or DEFAULT_MODEL
    return key, base.rstrip('/'), model


def _parse_items(content: str, w: int, h: int) -> list[dict] | None:
    content = (content or '').strip()
    v = None
    try:
        v = json.loads(content)
    except Exception:  # noqa: BLE001
        m = re.search(r'\[[\s\S]*\]', content)
        if m:
            try:
                v = json.loads(m.group(0))
            except Exception:  # noqa: BLE001
                v = None
    if v is None:
        # A dense band can hit max_tokens and return a truncated JSON array. Salvage every
        # complete object emitted before the cut; overlapping OCR bands cover the tail, so the
        # chapter still extracts instead of failing after retries.
        dec = json.JSONDecoder()
        start = content.find('[')
        if start < 0:
            start = content.find('{')
        if start >= 0:
            pos = start + (1 if content[start] == '[' else 0)
            salv = []
            n = len(content)
            while pos < n:
                j = content.find('{', pos)
                if j < 0:
                    break
                try:
                    obj, end = dec.raw_decode(content[j:])
                except Exception:  # noqa: BLE001
                    pos = j + 1
                    continue
                if isinstance(obj, dict):
                    salv.append(obj)
                pos = j + end
            if salv:
                v = salv
    if isinstance(v, dict):
        v = v.get('items') or v.get('bubbles') or []
    if not isinstance(v, list):
        return None
    items: list[dict] = []
    for it in v:
        if not isinstance(it, dict):
            continue
        s = str(it.get('s') or it.get('text') or '').strip()
        if not s:
            continue
        b = it.get('b') or it.get('box') or it.get('bbox')
        if not isinstance(b, list) or len(b) != 4:
            continue
        try:
            x0, y0, x1, y1 = [float(x) for x in b]
        except Exception:  # noqa: BLE001
            continue
        # Normalize 0..1000 coordinates; tolerate pixel coordinates if the model returns them.
        if max(abs(x0), abs(x1)) > 1000.5 or max(abs(y0), abs(y1)) > 1000.5:
            if max(abs(x0), abs(x1)) <= w + 2 and max(abs(y0), abs(y1)) <= h + 2:
                px = [x0, y0, x1, y1]
            else:
                continue
        else:
            px = [x0 / 1000.0 * w, y0 / 1000.0 * h, x1 / 1000.0 * w, y1 / 1000.0 * h]
        if px[1] > px[3]:
            px[1], px[3] = px[3], px[1]
        if px[0] > px[2]:
            px[0], px[2] = px[2], px[0]
        px[0] = max(0.0, min(float(w), px[0]))
        px[2] = max(0.0, min(float(w), px[2]))
        px[1] = max(0.0, min(float(h), px[1]))
        px[3] = max(0.0, min(float(h), px[3]))
        if px[2] - px[0] < 2 or px[3] - px[1] < 2:
            continue
        k = str(it.get('k') or 'bubble').strip().lower().replace('_', ' ').replace('-', ' ')
        bubble_like = any(w in k for w in ('bubble', 'speech', 'dialogue', 'talk', 'shout', 'oval', 'balloon'))
        kind = 'bubble' if (not k or bubble_like) and 'narration' not in k and 'caption' not in k else 'free'
        items.append({'k': kind, 's': s, 't': s, 'b': [round(v, 1) for v in px],
                      'tb': [round(v, 1) for v in px]})
    return items


def vlm_ocr(jpeg: bytes, w: int, h: int, env: dict | None = None, timeout: int = 120,
            retries: int = 5, logger=None) -> dict:
    key, base, model = _cfg(env)
    if not key:
        raise RuntimeError('VLM OCR key missing')
    send = jpeg
    try:
        from PIL import Image
        im = Image.open(io.BytesIO(jpeg)).convert('RGB')
        max_side = int(os.environ.get('VLM_MAX_SIDE', '2400'))
        if max(im.size) > max_side:
            im.thumbnail((max_side, max_side))
            buf = io.BytesIO()
            im.save(buf, 'JPEG', quality=85)
            send = buf.getvalue()
    except Exception:  # noqa: BLE001
        send = jpeg
    data_url = 'data:image/jpeg;base64,' + base64.b64encode(send).decode('ascii')
    body = {
        'model': model,
        'messages': [{'role': 'user', 'content': [
            {'type': 'text', 'text': PROMPT},
            {'type': 'image_url', 'image_url': {'url': data_url}},
        ]}],
        'temperature': 0.1,
        'max_tokens': int(os.environ.get('VLM_MAX_TOKENS', '8192')),
        'thinking': {'type': 'disabled'},
    }
    last = None
    for attempt in range(retries):
        try:
            r = requests.post(base + '/chat/completions',
                              headers={'Authorization': 'Bearer ' + key, 'Content-Type': 'application/json'},
                              json=body, timeout=timeout)
            if r.status_code != 200:
                last = RuntimeError(f'HTTP {r.status_code}: {r.text[:120]}')
                if r.status_code == 429:
                    wait = 8.0 * (attempt + 1)
                    ra = r.headers.get('retry-after') or r.headers.get('Retry-After')
                    if ra:
                        try:
                            wait = max(wait, min(60.0, float(ra)))
                        except ValueError:
                            pass
                    time.sleep(wait)
                else:
                    time.sleep(2.0 * (attempt + 1))
                continue
            d = r.json()
            msg = d['choices'][0]['message']
            content = msg.get('content') or ''
            items = _parse_items(content, w, h)
            if items is None:
                # retry on unparseable answer; a valid empty array is a legitimate empty band
                last = RuntimeError(f'unparseable VLM OCR: {content[:120]}')
                time.sleep(1.5)
                continue
            if logger:
                logger(f'VLM OCR {w}x{h}: {len(items)} item(s)')
            return {'w': w, 'h': h, 'items': items, 'backend': 'vlm'}
        except Exception as e:  # noqa: BLE001
            last = e
            time.sleep(2.0 * (attempt + 1))
    raise RuntimeError(f'VLM OCR failed: {last}')
