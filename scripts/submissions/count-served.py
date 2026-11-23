#!/usr/bin/env python3
"""Parse Rust server logs and report served='rust' vs fallbacks for `submissions` routes."""
import re
import sys
from collections import Counter

SUB_RX = re.compile(
    r'path="(?:'
    r'/api/v1/(?:courses|sections)/[^/]+/(?:'
    r'students/submissions(?:\.json)?(?:\?|"|$)'
    r'|submissions/(?:update_grades|bulk_mark_read)(?:\.json)?(?:\?|"|$)'
    r'|submissions/[^/]+/clear_unread(?:\.json)?(?:\?|"|$)'
    r'|assignments/gradeable_students(?:\.json)?(?:\?|"|$)'
    r'|assignments/[^/]+/(?:'
    r'submissions(?:[/.][^"]*)?'
    r'|anonymous_submissions/[^"]+'
    r'|gradeable_students(?:\.json)?(?:\?|"|$)'
    r'|submission_summary(?:\.json)?(?:\?|"|$)'
    r'|peer_reviews(?:\.json)?(?:\?|"|$)'
    r'|allocate(?:\.json)?(?:\?|"|$)'
    r')'
    r')'
    r'|/courses/[^/]+/assignments/[^/]+/(?:submissions|anonymous_submissions)(?:[/?"]|$)'
    r'|/submission_comments/[^"]+'
    r')'
)
SERVED_RX = re.compile(r'served="(rust|proxy|rails)"')
METHOD_RX = re.compile(r'method=([A-Z]+)')
PATH_RX = re.compile(r'path="([^"]+)"')
WHY_RX = re.compile(r'(?:why|fallback|reason)="([^"]+)"')
ANSI_RX = re.compile(r'\x1b\[[0-9;]*m')


def main():
    rust_count = 0
    proxy_count = 0
    api_rust = 0
    api_proxy = 0
    reasons = Counter()
    by_path = Counter()

    last_why = None
    for raw_line in sys.stdin:
        line = ANSI_RX.sub("", raw_line)
        if 'why="' in line or 'fallback="' in line or 'reason="' in line:
            m = WHY_RX.search(line)
            if m:
                last_why = m.group(1)
        if 'served="' in line:
            sm = SERVED_RX.search(line)
            pm = PATH_RX.search(line)
            mm = METHOD_RX.search(line)
            if not (sm and pm):
                last_why = None
                continue
            path = pm.group(1)
            if SUB_RX.search(line):
                served = sm.group(1)
                is_api = path.startswith("/api/v1/")
                norm_path = re.sub(r'/\d+', '/:id', path.split("?")[0])
                key = f"{mm.group(1) if mm else '?'} {norm_path}"
                if served == "rust":
                    rust_count += 1
                    if is_api:
                        api_rust += 1
                    by_path[(key, "rust")] += 1
                else:
                    proxy_count += 1
                    if is_api:
                        api_proxy += 1
                    reasons[last_why or "(unrouted/unknown)"] += 1
                    by_path[(key, "proxy")] += 1
            last_why = None

    total = rust_count + proxy_count
    api_total = api_rust + api_proxy
    pct = (100.0 * rust_count / total) if total else 0.0
    api_pct = (100.0 * api_rust / api_total) if api_total else 0.0
    print(f"Submissions requests: {rust_count} of {total} served by Rust ({pct:.1f}%), {proxy_count} proxied")
    print(f"Submissions API only: {api_rust} of {api_total} served by Rust ({api_pct:.1f}%), {api_proxy} proxied")
    if reasons:
        print("Top fallback reasons:")
        for r, c in reasons.most_common(30):
            print(f"  {c:5d}  {r}")
    print("By endpoint:")
    for (k, s), c in sorted(by_path.items(), key=lambda x: (-x[1], x[0])):
        print(f"  {c:5d}  {s:5s}  {k}")


if __name__ == "__main__":
    main()
