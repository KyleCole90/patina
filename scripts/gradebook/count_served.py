#!/usr/bin/env python3
"""Gate 3: Count served='rust' vs served='proxy' (with fallback reasons) for gradebook routes."""
import collections, re, sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
GB_PATH = re.compile(
    r"^/(?:api/v1/)?courses/[^/]+/(?:"
    r"gradebook(?:$|/|(?=_settings|_filters|_history|_upload|_csv))"
    r"|grades(?:$|/)"
    r"|custom_gradebook_column"
    r"|late_policy"
    r"|save_assignment_order"
    r"|grading_rubrics"
    r")"
)
SERVED_RE = re.compile(r'served="(rust|proxy)"\s+method=(\S+)\s+path="([^"]+)"\s+status=(\d+)')
FALLBACK_RE = re.compile(r'fallback="([^"]+)"\s+method=(\S+)\s+path="([^"]+)"')

gb_rust = 0
gb_proxy = 0
all_rust = 0
all_proxy = 0
by_path_rust = collections.Counter()
by_path_proxy = collections.Counter()
fallbacks = collections.Counter()

def norm_path(p):
    p = p.split("?")[0]
    p = re.sub(r"/\d+", "/:id", p)
    return p

for raw in sys.stdin:
    line = ANSI.sub("", raw)
    mf = FALLBACK_RE.search(line)
    if mf:
        reason, method, path = mf.groups()
        if GB_PATH.search(path):
            fallbacks[(reason, f"{method} {norm_path(path)}")] += 1
    ms = SERVED_RE.search(line)
    if ms:
        served, method, path, status = ms.groups()
        if path == "/health_check":
            continue
        if served == "rust":
            all_rust += 1
        else:
            all_proxy += 1
        if GB_PATH.search(path):
            key = f"{method} {norm_path(path)}"
            if served == "rust":
                gb_rust += 1
                by_path_rust[key] += 1
            else:
                gb_proxy += 1
                by_path_proxy[key] += 1

gb_total = gb_rust + gb_proxy
pct = (100.0 * gb_rust / gb_total) if gb_total else 0.0
print(f"Gradebook routes: {gb_rust} / {gb_total} served by Rust ({pct:.1f}%), {gb_proxy} proxied")
print(f"All routes during Gate 2: {all_rust} served by Rust, {all_proxy} proxied")
print("\nGradebook served by Rust (by route):")
for k, v in by_path_rust.most_common():
    print(f"  {v:4d}  {k}")
if by_path_proxy:
    print("\nGradebook proxied (by route):")
    for k, v in by_path_proxy.most_common():
        print(f"  {v:4d}  {k}")
if fallbacks:
    print("\nTop fallback reasons (gradebook):")
    for (reason, route), v in fallbacks.most_common(15):
        print(f"  {v:4d}  {reason}  [{route}]")
