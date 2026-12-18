#!/usr/bin/env python3
"""Record the /api/v1 requests a check-suite run issued, by route template.

    capture.py OUT.json RUN_DIR...

Reads Rails' puma log (server-*.log: full URL with query string) and the Rust
server's log (rust-*.log: served lines, path only) of each run dir. Numeric
and other id segments become ":id"; each template keeps its request count and
its most common query strings, with ids in them left as recorded (cases.py
maps them onto the seed).
"""
import collections
import glob
import json
import os
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
PUMA = re.compile(r'"(GET|POST|PUT|PATCH|DELETE) (/api/v1/[^ "]*) HTTP')
RUST = re.compile(r'served="?(?:rust|proxy)"? method=(\S+) path="?(/api/v1/[^" ]*)')
ID = re.compile(r"^(\d+|\d+~\d+|sis_[^/]+|self|[0-9a-f]{8}-[0-9a-f-]{27}|[0-9a-f]{32,}|[0-9A-Za-z]{40,})$")


def template(path):
    return "/".join(":id" if ID.match(p) else p for p in path.rstrip("/").split("/"))


def family(tpl):
    segs = [s for s in tpl.split("/")[3:] if s != ":id"]
    return "/".join(segs[:2]) or "/"


def main(out, dirs):
    hits = collections.Counter()
    queries = collections.defaultdict(collections.Counter)
    paths = collections.defaultdict(collections.Counter)
    for d in dirs:
        for f in glob.glob(os.path.join(d, "server-*.log")) + glob.glob(os.path.join(d, "rust-*.log")):
            rust = os.path.basename(f).startswith("rust-")
            with open(f, errors="replace") as fh:
                for line in fh:
                    if "/api/v1/" not in line:
                        continue
                    m = (RUST if rust else PUMA).search(ANSI.sub("", line))
                    if not m:
                        continue
                    meth, url = m.groups()
                    path, _, q = url.partition("?")
                    key = (meth, template(path))
                    hits[key] += 1
                    paths[key][path] += 1
                    if not rust:
                        queries[key][q] += 1
    rows = []
    for (meth, tpl), n in hits.most_common():
        rows.append({"method": meth, "template": tpl, "family": family(tpl), "hits": n,
                     "paths": [p for p, _ in paths[(meth, tpl)].most_common(3)],
                     "queries": [q for q, _ in queries[(meth, tpl)].most_common(4)]})
    json.dump(rows, open(out, "w"), indent=1)
    fam = collections.Counter()
    for r in rows:
        fam[r["family"]] += r["hits"]
    print(f"{len(rows)} templates, {sum(hits.values())} requests")
    for f, n in fam.most_common(25):
        print(f"{n:7d} {f}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
