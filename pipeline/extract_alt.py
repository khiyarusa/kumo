#!/usr/bin/env python3
"""CLI: extract one comic chapter from the series' configured fallback source (e.g. manhwa18).

Used automatically by extract_comic.py for placeholder chapters, or manually to repair one.
"""
from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from alt_source import run_alt_extract
from common import Kuru, Paths, load_env, load_series, read_json


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--series', required=True)
    ap.add_argument('--chapter', required=True)
    ap.add_argument('--force', action='store_true')
    args = ap.parse_args()
    series = load_series(args.series)
    paths = Paths(series)
    key = str(args.chapter).strip()
    ex = paths.ch(key) / 'extract.json'
    if ex.exists() and (paths.ch(key) / 'extract.ok').exists() and not args.force:
        d = read_json(ex, {}) or {}
        if d.get('done') and d.get('alt_source'):
            print(f'ch{key}: fallback extraction already done')
            return
    env = load_env(series.base)
    kuru = Kuru(env)
    run_alt_extract(series, paths, key, kuru, tag='E')


if __name__ == '__main__':
    main()
