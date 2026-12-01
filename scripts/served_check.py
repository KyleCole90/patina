#!/usr/bin/env python3
"""Checks `served.served_by` on a slot: a Rust-served path, a path Rust
proxies, and a request sent to Rails directly must come back as "rust",
"proxy" and "rails". Usage: served_check.py <slot>"""
import os
import subprocess
import sys
import urllib.error
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
slot = sys.argv[1] if len(sys.argv) > 1 else "12"
os.environ.setdefault("CANVAS_RUST_SERVER_NAME", f"canvas-rust-test-server-{slot}")
from served import served_by  # noqa: E402


def ip(name):
    return subprocess.check_output(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], text=True).strip()


rust, rails = f"http://{ip(f'canvas-rust-test-server-{slot}')}:3000", f"http://{ip(f'canvas-test-server-{slot}')}:3000"


def get(url):
    r = urllib.request.Request(url, headers={"Host": "127.0.0.1:3000", "Accept": "application/json"})
    try:
        r = urllib.request.urlopen(r)
    except urllib.error.HTTPError as e:
        r = e
    r.read()
    return r.headers


cases = [
    ("Rust serves /health_check", rust + "/health_check", "rust"),
    ("Rust serves /api/v1/users/self (401)", rust + "/api/v1/users/self", "rust"),
    ("Rust proxies /api/v1/an_unported_route", rust + "/api/v1/an_unported_route", "proxy"),
    ("Rails directly", rails + "/api/v1/users/self", "rails"),
]
bad = 0
for label, url, want in cases:
    got = served_by(get(url))
    bad += got != want
    print(f"{'OK  ' if got == want else 'FAIL'} {label}: {got}")
sys.exit(1 if bad else 0)
