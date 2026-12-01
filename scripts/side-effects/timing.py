#!/usr/bin/env python3
"""Per-request time on the slot's Rust server: N sequential keep-alive GETs
of one API and one page with a real login cookie. Prints median and p90 ms.
Usage: timing.py <slot> <cookie-file> [n]"""
import http.client, statistics, subprocess, sys, time
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402
SLOT, CK, N = int(sys.argv[1]), open(sys.argv[2]).read().strip(), int(sys.argv[3]) if len(sys.argv) > 3 else 300
host = subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", f"canvas-rust-test-server-{SLOT}"], text=True).strip()
c = http.client.HTTPConnection(host, 3000)
for path, accept in [("/api/v1/users/self", "application/json"), ("/profile/settings", "text/html")]:
    ts, served = [], 0
    for i in range(N + 20):
        t = time.perf_counter()
        c.request("GET", path, headers={"Host": "127.0.0.1:3000", "Accept": accept, "Cookie": CK})
        r = c.getresponse(); r.read()
        if i >= 20:
            ts.append((time.perf_counter() - t) * 1000)
            served += rust_served(r) and r.status == 200
    ts.sort()
    print(f"{path}: median {statistics.median(ts):.2f} ms, p90 {ts[int(len(ts) * .9)]:.2f} ms, rust-served 200s {served}/{N}")
