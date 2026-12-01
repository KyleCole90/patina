#!/usr/bin/env python3
"""The schema inputs hash the stored introspection answer records: sha256 over
app/graphql/**/*.rb, sorted by path, each as "<path>\\n<content>\\n".
The Rust test `introspection::tests::inputs_hash_matches` computes the same.
Usage: inputs_hash.py [REPO_ROOT]"""
import hashlib, os, sys

root = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
paths = []
for d, _, files in os.walk(os.path.join(root, "app/graphql")):
    paths += [os.path.relpath(os.path.join(d, f), root) for f in files if f.endswith(".rb")]
h = hashlib.sha256()
for p in sorted(paths):
    h.update(p.encode() + b"\n" + open(os.path.join(root, p), "rb").read() + b"\n")
print(h.hexdigest())
