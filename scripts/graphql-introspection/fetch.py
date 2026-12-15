#!/usr/bin/env python3
"""POST GraphiQL's IntrospectionQuery the way GraphiQL sends it (no
operationName, no variables) and print the raw response body. The document
is crates/web-graphql/src/routes/graphql/introspection/query.graphql.
Usage: fetch.py BASE_URL [PSEUDONYM_ID]"""
import json, os, sys, urllib.request
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

base = sys.argv[1].rstrip("/")
doc = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../crates/web-graphql/src/routes/graphql/introspection/query.graphql")).read()
h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
     "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
if len(sys.argv) > 2:
    h["X-Canvas-Test-Pseudonym"] = sys.argv[2]
req = urllib.request.Request(f"{base}/api/graphql", data=json.dumps({"query": doc}).encode(), headers=h, method="POST")
try:
    r = urllib.request.urlopen(req, timeout=120)
except urllib.error.HTTPError as e:
    r = e
sys.stderr.write(f"status={r.status} served={'rails' if (not rust_served(r.headers)) else 'rust'}\n")
sys.stdout.write(r.read().decode())
