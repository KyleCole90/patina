#!/usr/bin/env python3
"""Count served="rust" vs served="proxy" (and top fallback reasons) across
all requests and course-context requests from canvas-rust-test-server logs."""
import re
import sys
from collections import Counter

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
SERVED_RE = re.compile(r'served="(rust|proxy)"\s+method=(\w+)\s+path="([^"]+)"\s+status=(\d+)')
FALLBACK_RE = re.compile(r'fallback="([^"]+)"\s+method=(\w+)\s+path="([^"]+)"')
ERROR_RE = re.compile(r"\bERROR\b")
WARN_ACT_RE = re.compile(r"recent_activity:")


def is_course_context_path(path):
    p = path.split("?", 1)[0].rstrip("/")
    if p.startswith("/api/v1/courses/") and p.count("/") >= 4:
        return True
    if p.startswith("/courses/") and p.count("/") >= 2:
        return True
    if p.startswith("/api/v1/sections/") and p.count("/") >= 4:
        sub = p.split("/", 4)[4].removesuffix(".json")
        if sub == "enrollments" or sub.startswith(("students/submissions", "submissions/")) or "/submissions" in sub or "/peer_reviews" in sub or "/submission_summary" in sub or "/anonymous_submissions" in sub:
            return True
    return False


lines = open(sys.argv[1]).read().splitlines() if len(sys.argv) > 1 else sys.stdin.read().splitlines()
since = sys.argv[2] if len(sys.argv) > 2 else None

all_rust = all_proxy = 0
cc_rust = cc_proxy = 0
errors = act_warns = 0
fallbacks = Counter()
cc_fallbacks = Counter()

for raw in lines:
    line = ANSI_RE.sub("", raw)
    if since:
        # tracing timestamps look like 2026-11-24T09:10:00.123456Z
        ts_m = re.match(r"^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})", line)
        if ts_m and ts_m.group(1) < since[:19]:
            continue
    if ERROR_RE.search(line):
        errors += 1
    if WARN_ACT_RE.search(line):
        act_warns += 1
    m = FALLBACK_RE.search(line)
    if m:
        reason, method, path = m.groups()
        fallbacks[reason] += 1
        if is_course_context_path(path):
            cc_fallbacks[reason] += 1
        continue
    m = SERVED_RE.search(line)
    if m:
        who, method, path, _status = m.groups()
        if who == "rust":
            all_rust += 1
            if is_course_context_path(path):
                cc_rust += 1
        else:
            all_proxy += 1
            if is_course_context_path(path):
                cc_proxy += 1

all_tot = all_rust + all_proxy
cc_tot = cc_rust + cc_proxy
print(f"All requests:            {all_rust}/{all_tot} served by Rust ({100.0*all_rust/all_tot if all_tot else 0:.1f}%), {all_proxy} proxied")
print(f"Course-context requests: {cc_rust}/{cc_tot} served by Rust ({100.0*cc_rust/cc_tot if cc_tot else 0:.1f}%), {cc_proxy} proxied")
print(f"ERROR lines: {errors}, recent_activity warnings: {act_warns}")
if cc_fallbacks:
    print("\nTop course-context fallback reasons:")
    for reason, n in cc_fallbacks.most_common(10):
        print(f"  {n:4d}  {reason}")
