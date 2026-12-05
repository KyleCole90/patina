#!/usr/bin/env python3
"""Count which `Fallback` reasons a spec run's traffic hit, from the Rust logs.

The Rust server logs `fallback="<reason>" method=.. path=..` when a handler
gives a request back, then `served="proxy" ... example=..` when it forwards
it. A proxied request with no fallback line before it hit no Rust route
(unregistered). Each reason is mapped back to the `Fallback("<reason>")`
literals in rust/crates.

Usage: rust/scripts/proxied-hits.py <tsv out> <run dir>...
Prints a summary to stdout.
"""
import collections
import glob
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
ANSI = re.compile(r"\x1b\[[0-9;]*m")
FALLBACK = re.compile(r'fallback=("(?:[^"\\]|\\.)*"|\S+) method=(\S+) path=("(?:[^"\\]|\\.)*"|\S+)')
SERVED = re.compile(r'served="?(rust|proxy)"? method=(\S+) path=("(?:[^"\\]|\\.)*"|\S+)(?: status=(\d+))?(?:.*?example="([^"]*)")?')
SITE = re.compile(r'Fallback\(\s*"((?:[^"\\]|\\.)*)"', re.S)
ID_SEG = re.compile(r"^(\d+|\d+~\d+|\w*:?[0-9a-f]{8}-[0-9a-f-]{27}|sis_[^/]+|self|[A-Za-z0-9_-]{20,})$")


def unquote(s):
    return s[1:-1].replace('\\"', '"').replace("\\\\", "\\") if s.startswith('"') else s


def route(method, path):
    return method + " " + "/".join(":id" if ID_SEG.match(p) else p for p in path.split("/"))


def sites():
    by_reason = collections.defaultdict(list)
    for f in sorted(glob.glob(os.path.join(ROOT, "rust/crates/**/*.rs"), recursive=True)):
        text = open(f, encoding="utf-8", errors="replace").read()
        rel = os.path.relpath(f, ROOT)
        for m in SITE.finditer(text):
            by_reason[m.group(1).replace('\\"', '"')].append(f"{rel}:{text.count(chr(10), 0, m.start()) + 1}")
    # lines, as `git grep -c 'Fallback('` counts them
    total = sum(sum("Fallback(" in line for line in open(f, errors="replace"))
                for f in glob.glob(os.path.join(ROOT, "rust/crates/**/*.rs"), recursive=True))
    return by_reason, total


def main():
    out, runs = sys.argv[1], sys.argv[2:]
    hits = collections.Counter()
    example = {}
    routes = collections.defaultdict(collections.Counter)  # route -> {rust, proxy}
    reason_routes = collections.defaultdict(collections.Counter)
    served = collections.Counter()
    for log in sorted(f for r in runs for f in glob.glob(os.path.join(r, "rust-*.log"))):
        pending = collections.defaultdict(collections.deque)  # (method, path) -> reasons
        for line in open(log, errors="replace"):
            line = ANSI.sub("", line)
            m = FALLBACK.search(line)
            if m:
                pending[(m.group(2), unquote(m.group(3)))].append(unquote(m.group(1)))
                continue
            m = SERVED.search(line)
            if not m:
                continue
            who, method, path, ex = m.group(1), m.group(2), unquote(m.group(3)), m.group(5) or ""
            served[who] += 1
            r = route(method, path.split("?")[0])
            routes[r][who] += 1
            if who == "proxy":
                q = pending.get((method, path))
                reason = q.popleft() if q else "(unregistered route)"
                if reason == "(unregistered route)":
                    reason = f"(unregistered) {r}"
                hits[reason] += 1
                example.setdefault(reason, ex)
                reason_routes[reason][r] += 1
    by_reason, total_sites = sites()
    # reasons built outside a `Fallback("..")` literal (forward_parts, gate
    # macros): point at the line holding the string instead
    passed = {}
    for reason in hits:
        if reason in by_reason or reason.startswith("("):
            continue
        quoted = '"' + reason.replace('"', '\\"') + '"'
        for f in sorted(glob.glob(os.path.join(ROOT, "rust/crates/**/*.rs"), recursive=True)):
            for i, line in enumerate(open(f, errors="replace"), 1):
                if quoted in line:
                    passed.setdefault(reason, []).append(f"{os.path.relpath(f, ROOT)}:{i} (not a Fallback literal)")
    with open(out, "w") as f:
        f.write("reason\tsite\thits\texample spec\n")
        for reason, n in hits.most_common():
            f.write(f"{reason}\t{', '.join(by_reason.get(reason, []) or passed.get(reason, [])) or '-'}\t{n}\t{example[reason]}\n")
    hit_sites = sum(len(by_reason.get(r, [])) for r in hits)
    unique = sum(1 for r in hits if len(by_reason.get(r, [])) == 1)
    print(f"served rust={served['rust']} proxy={served['proxy']}")
    print(f"reasons hit={len(hits)} named={sum(1 for r in hits if not r.startswith('(unregistered)'))}")
    print(f"literal sites={sum(map(len, by_reason.values()))} of Fallback( total={total_sites}; "
          f"sites whose reason was hit={hit_sites} (reasons naming exactly one site: {unique})")
    print("proxied by route (proxy/rust):")
    for r, c in sorted(routes.items(), key=lambda kv: -kv[1]["proxy"]):
        if c["proxy"]:
            print(f"  {c['proxy']}/{c['rust']}\t{r}")
    print("routes 100% proxied:")
    for r, c in sorted(routes.items(), key=lambda kv: -kv[1]["proxy"]):
        if c["proxy"] and not c["rust"]:
            print(f"  {c['proxy']}\t{r}")


if __name__ == "__main__":
    main()
