#!/usr/bin/env python3
"""Gate 3 helper: summarize served="rust" vs proxy fallbacks from canvas-rust-test-server-8 logs."""
import re, subprocess, sys
from collections import Counter

ANSI = re.compile(r'\x1b\[[0-9;]*m')
since = sys.argv[1] if len(sys.argv) > 1 else "10m"
container = sys.argv[2] if len(sys.argv) > 2 else "canvas-rust-test-server-8"
out = subprocess.check_output(
    ["docker", "logs", "--since", since, container],
    stderr=subprocess.STDOUT,
    text=True,
)
rust_paths = Counter()
proxy_reasons = Counter()
rust_total = 0
proxy_total = 0
last_fallback = {}

for raw in out.splitlines():
    line = ANSI.sub("", raw)
    m_fb = re.search(r'fallback="([^"]+)"\s+method=([A-Z]+)\s+path="([^"]+)"', line)
    if m_fb:
        last_fallback[(m_fb.group(2), m_fb.group(3))] = m_fb.group(1)
        continue
    m_served = re.search(r'served="([^"]+)"', line)
    if not m_served:
        continue
    served = m_served.group(1)
    m_path = re.search(r'path="([^"]+)"', line)
    m_method = re.search(r'method="?([A-Z]+)"?', line)
    path = m_path.group(1) if m_path else "?"
    method = m_method.group(1) if m_method else "?"
    norm_path = re.sub(r'/\d+(?=/|$)', '/:id', path)
    if served == "rust":
        rust_total += 1
        rust_paths[(method, norm_path)] += 1
    else:
        proxy_total += 1
        reason = last_fallback.pop((method, path), "unregistered")
        proxy_reasons[(served, method, norm_path, reason)] += 1

print(f"=== Gate 3 Summary ({container}, since {since}) ===")
print(f"served=rust: {rust_total}  |  other/proxy: {proxy_total}")
print("\nTop served=rust routes:")
for (m, p), n in rust_paths.most_common(60):
    print(f"  {n:4d}  {m:7s} {p}")
print("\nTop fallback/proxy reasons:")
for (s, m, p, r), n in proxy_reasons.most_common(40):
    print(f"  {n:4d}  [{s}] {m:7s} {p}  -- {r}")
