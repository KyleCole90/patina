#!/usr/bin/env python3
"""Gate 1 for IntrospectionQuery: Rails vs Rust, same request, compare status
and body. Cases: an account admin (the graphiql spec's user), a student, no
login, and a different introspection document (must go to Rails).
Usage: http_diff.py RAILS_URL RUST_URL ADMIN_PSEUDONYM STUDENT_PSEUDONYM"""
import json, os, sys, urllib.request, urllib.error
import os, sys; sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..')); from served import rust_served  # noqa: E402

rails, rust, admin, student = sys.argv[1:5]
doc = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../crates/web-graphql/src/routes/graphql/introspection/query.graphql")).read()


def post(base, pid, query):
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid:
        h["X-Canvas-Test-Pseudonym"] = pid
    req = urllib.request.Request(base + "/api/graphql", data=json.dumps({"query": query}).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req, timeout=120)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("content-type"), r.read(), rust_served(r.headers)


cases = [("admin", admin, doc), ("student", student, doc), ("logged out", None, doc),
         ("other document", admin, doc.replace("description\n", "description\n      isRepeatable\n", 1))]
ok = 0
for name, pid, q in cases:
    a, b = post(rails, pid, q), post(rust, pid, q)
    same = a[0] == b[0] and a[1] == b[1] and json.loads(a[2]) == json.loads(b[2])
    ok += same
    print(f"{'OK  ' if same else 'DIFF'} {name}: status={a[0]}/{b[0]} bytes={len(a[2])}/{len(b[2])} "
          f"byte-identical={a[2] == b[2]} served={'rust' if b[3] else 'proxied'}")
print(f"SUMMARY: {ok}/{len(cases)} identical")
sys.exit(ok != len(cases))
