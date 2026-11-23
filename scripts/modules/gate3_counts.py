#!/usr/bin/env python3
"""Parse `docker logs canvas-rust-test-server-<slot>` for Gate 3 `modules` counts.
Usage: docker logs --since <iso> canvas-rust-test-server-11 2>&1 | python3 rust/scripts/modules/gate3_counts.py"""

import collections
import re
import sys

MODULE_PATH_RE = re.compile(
    r"^(/api/v1)?/courses/[^/]+/(modules|module_item_sequence|module_item_redirect|collapse_all_modules|mastery_paths)(/|$|\.)"
)
SERVED_RE = re.compile(r'served="(rust|proxy)"\s+method=(\S+)\s+path="([^"]+)"\s+status=(\d+)')
FALLBACK_RE = re.compile(r'fallback="([^"]+)"\s+method=(\S+)\s+path="([^"]+)"')

total_rust = 0
total_proxy = 0
mod_rust = 0
mod_proxy = 0
by_kind = collections.Counter()
fallbacks = collections.Counter()
pending_fb = {}

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")

for raw_line in sys.stdin:
    line = ANSI_RE.sub("", raw_line)
    m = FALLBACK_RE.search(line)
    if m:
        reason, method, path = m.group(1), m.group(2), m.group(3)
        if MODULE_PATH_RE.match(path):
            fallbacks[reason] += 1
        continue
    m = SERVED_RE.search(line)
    if m:
        served, method, path, status = m.group(1), m.group(2), m.group(3), m.group(4)
        if served == "rust":
            total_rust += 1
        else:
            total_proxy += 1
        if MODULE_PATH_RE.match(path):
            if served == "rust":
                mod_rust += 1
            else:
                mod_proxy += 1
            # Normalize numeric IDs for breakdown
            norm = re.sub(r"/\d+", "/:id", path)
            by_kind[(served, method, norm)] += 1

total_all = total_rust + total_proxy
mod_all = mod_rust + mod_proxy
pct_all = (100.0 * total_rust / total_all) if total_all else 0.0
pct_mod = (100.0 * mod_rust / mod_all) if mod_all else 0.0

print(f"ALL routes:     {total_rust}/{total_all} served by Rust ({pct_all:.1f}%)")
print(f"MODULES routes: {mod_rust}/{mod_all} served by Rust ({pct_mod:.1f}%)")
print("\nTop modules fallbacks:")
for reason, n in fallbacks.most_common(25):
    print(f"  {n:4d}  {reason}")
print("\nModules route breakdown (served, method, path):")
for (served, method, norm), n in by_kind.most_common(40):
    print(f"  {n:4d}  {served:5s} {method:6s} {norm}")
