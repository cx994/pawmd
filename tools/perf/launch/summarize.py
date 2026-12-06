#!/usr/bin/env python3
"""Markdown tables from run.py's runs.jsonl: median (min–max) per build and scenario.

    python3 tools/perf/launch/summarize.py <out>/runs.jsonl
"""
import json, statistics, sys
from collections import defaultdict


def med(xs, digits=0):
    xs = [x for x in xs if x is not None]
    if not xs:
        return '—'
    f = lambda v: f'{v:.{digits}f}'
    m = statistics.median(xs)
    return f(m) if len(xs) == 1 else f'{f(m)} ({f(min(xs))}–{f(max(xs))})'


def pct(xs, q):
    xs = sorted(x for x in xs if x is not None)
    return xs[min(len(xs) - 1, int(len(xs) * q))] if xs else None


def responsive(r):
    """The first scroll probe that reached the display within 100 ms (before the text shows, a
    scroll changes nothing on screen, so no probe counts)."""
    for p in r.get('probe_latency') or []:
        if p['to_glass'] is not None and p['to_glass'] <= 100:
            return p['queued']
    return None


def main():
    rows = [json.loads(l) for l in open(sys.argv[1])]
    by = defaultdict(list)
    for r in rows:
        by[(r['scenario'], r['build'])].append(r)
    builds = list(dict.fromkeys(r['build'] for r in rows))
    scenarios = list(dict.fromkeys(r['scenario'] for r in rows))
    print('| Scenario | Build | Runs | Window (ms) | First frame (ms) | Content (ms) | Footprint (MiB) | Peak (MiB) | Idle CPU (%) |')
    print('|---|---|---:|---:|---:|---:|---:|---:|---:|')
    for s in scenarios:
        for b in builds:
            rs = by.get((s, b))
            if not rs:
                continue
            content = [r.get('content') for r in rs] if not s.startswith(('type', 'scroll', 'respond')) else [None]
            print(f"| {s} | {b} | {len(rs)} | {med([r.get('window') for r in rs])} | {med([r.get('first_present') for r in rs])} | "
                  f"{med(content)} | {med([r.get('footprint_mib') for r in rs])} | {med([r.get('peak_mib') for r in rs])} | "
                  f"{med([r.get('idle_cpu_pct') for r in rs], 2)} |")
    typing = [k for k in by if k[0].startswith('type')]
    if typing:
        print('\n| Typing | Build | Keys | Key to display p50 (ms) | p95 | max | Main-thread wait p95 (ms) |')
        print('|---|---|---:|---:|---:|---:|---:|')
        for s in dict.fromkeys(k[0] for k in typing):
            for b in builds:
                ps = [p for r in by.get((s, b), []) for p in r.get('probe_latency') or []]
                if not ps:
                    continue
                g = [p['to_glass'] for p in ps]
                print(f"| {s} | {b} | {len(ps)} (no frame: {sum(x is None for x in g)}) | {med(g, 1).split(' ')[0]} | {pct(g, .95)} | "
                      f"{max(x for x in g if x is not None)} | {pct([p['wait'] for p in ps], .95)} |")
    scrolling = [k for k in by if k[0].startswith('scroll')]
    if scrolling:
        print('\n| Scrolling | Build | Runs | Refreshes | Frames shown | Refreshes missed | Rendered, never shown | Longest gap (ms) |')
        print('|---|---|---:|---:|---:|---:|---:|---:|')
        for s in dict.fromkeys(k[0] for k in scrolling):
            for b in builds:
                rs = [r['scroll'] for r in by.get((s, b), []) if r.get('scroll')]
                if not rs:
                    continue
                print(f"| {s} | {b} | {len(rs)} | {med([r['expected'] for r in rs])} | {med([r['presented'] for r in rs])} | "
                      f"{med([r['missed'] for r in rs])} | {med([r['unshown'] for r in rs])} | {med([r['gap_max'] for r in rs], 1)} |")
    resp = [k for k in by if k[0].startswith('respond')]
    if resp:
        print('\n| 100 MB file | Build | Runs | Text shown (ms, open-100mb) | Scrolls within 100 ms from (ms) | Longest main-thread wait for a scroll (ms) |')
        print('|---|---|---:|---:|---:|---:|')
        for s in dict.fromkeys(k[0] for k in resp):
            for b in builds:
                rs = by.get((s, b), [])
                shown = [r.get('content') for r in by.get(('open-100mb', b), [])]
                waits = [max([p['wait'] for p in r.get('probe_latency') or []] or [0]) for r in rs]
                print(f"| {s} | {b} | {len(rs)} | {med(shown)} | {med([responsive(r) for r in rs])} | {med(waits)} |")

if __name__ == '__main__':
    main()
