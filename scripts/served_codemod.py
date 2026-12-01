#!/usr/bin/env python3
"""Rewrites parity scripts that tell a Rust-served response by its missing
`X-Request-Context-Id` header to ask `served.rust_served(headers)` instead.
Usage: served_codemod.py <file>...  Prints each file's rewrite count; a file
with a header test left that it can't rewrite is listed as LEFT."""
import os
import re
import sys

H = r"""["']x-request-context-id["']"""
EXPR = r"[A-Za-z_][\w.]*(?:\[\d+\])?"
RULES = [
    # "x-request-context-id" not in {k.lower() for k in r.headers.keys()}
    (rf"{H}\s+not\s+in\s+\{{\s*k\.lower\(\)\s+for\s+k\s+in\s+({EXPR})\.keys\(\)\s*\}}", r"rust_served(\1)"),
    (rf"{H}\s+in\s+\{{\s*k\.lower\(\)\s+for\s+k\s+in\s+({EXPR})\.keys\(\)\s*\}}", r"(not rust_served(\1))"),
    # not r.headers.get("x-request-context-id")
    (rf"\bnot\s+({EXPR})\.get\(\s*{H}\s*\)", r"rust_served(\1)"),
    # r.getheader("x-request-context-id") is None
    (rf"({EXPR})\.getheader\(\s*{H}\s*\)\s+is\s+None", r"rust_served(\1)"),
    (rf"({EXPR})\.getheader\(\s*{H}\s*\)\s+is\s+not\s+None", r"(not rust_served(\1))"),
    # r.headers.get("x-request-context-id") (truthy when Rails answered)
    (rf"({EXPR})\.get\(\s*{H}\s*\)", r"(not rust_served(\1))"),
    # "x-request-context-id" not in h / in h
    (rf"{H}\s+not\s+in\s+({EXPR})", r"rust_served(\1)"),
    (rf"{H}\s+in\s+({EXPR})", r"(not rust_served(\1))"),
]
IMPORT = "import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), {rel!r})); from served import rust_served  # noqa: E402\n"


def rewrite(path):
    src = open(path).read()
    n = 0
    for pat, rep in RULES:
        src, k = re.subn(pat, rep, src, flags=re.IGNORECASE)
        n += k
    if n and "from served import rust_served" not in src:
        here = os.path.dirname(os.path.abspath(path))
        root = os.path.dirname(os.path.abspath(__file__))
        line = IMPORT.format(rel=os.path.relpath(root, here))
        lines = src.splitlines(keepends=True)
        # after the first top-level import (after `from __future__` if any)
        at = next((i for i, l in enumerate(lines) if re.match(r"(import|from)\s", l)), 0)
        while lines[at].startswith("from __future__") and at + 1 < len(lines):
            at += 1
        at += 1
        lines.insert(at, line)
        src = "".join(lines)
    left = [l.strip() for l in src.splitlines() if re.search(H, l, re.IGNORECASE)
            and not re.search(r"page_view_update_url\|request_id\|X-Request-Context-Id", l)
            and not l.strip().startswith("#")]
    open(path, "w").write(src)
    return n, left


if __name__ == "__main__":
    for p in sys.argv[1:]:
        n, left = rewrite(p)
        print(f"{n:3d} {p}")
        for l in left:
            print(f"    LEFT {l}")
