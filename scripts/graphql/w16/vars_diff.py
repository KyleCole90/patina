#!/usr/bin/env python3
"""graphql-a gate 1 for required-variable errors: every op in the graphql-a
files whose handler calls `variables::required_variable`, sent with no
variables (Rails: 200 with graphql-ruby's variable errors, Rust the same)
and with a wrong-typed value (Rails' coercion error; Rust proxies it).
Args: rails_url rust_url setup.json src_dir"""
import json, os, re, sys, urllib.request, urllib.error
here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here + "/../..")
sys.path.insert(0, here + "/../../graphql-reads")
from gqldiff import paths
from served import rust_served

rails, rust, setup, src = sys.argv[1:5]
S = json.load(open(setup))
FILES = ["ops_grading", "ops_inbox_outcomes", "ops_reads", "ops_wave10", "ops_batch2", "ops_extra"]


def ops():
    out = []
    for f in FILES:
        s = open(f"{src}/{f}.rs").read()
        docs = dict(re.findall(r'const (DOC_\w+): &str = r#"(.*?)"#;', s, re.S))
        keys = dict(re.findall(r'(\w+): doc_hash\((DOC_\w+)\)', s))
        fns = {}
        for m in re.finditer(r'\n(?:pub(?:\(crate\))? )?async fn (\w+)\(req: &GqlRequest', s):
            end = s.find("async fn ", m.end())
            body = s[m.end(): end if end > 0 else len(s)]
            v = re.findall(r'required_variable\(req, "(\w+)"\)', body)
            if v:
                fns[m.group(1)] = v
        for op, key, fn in re.findall(r'"(\w+)" => Some\(if req\.doc_hash == h\.(\w+) \{\s*(\w+)\(req\)', s):
            if fn in fns and key in keys and keys[key] in docs:
                out.append((f, op, docs[keys[key]], fns[fn]))
    return out


def post(base, pid, op, doc, v):
    body = json.dumps({"operationName": op, "query": doc, "variables": v}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0", "X-Canvas-Test-Pseudonym": str(pid)}
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        r = urllib.request.urlopen(req, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    raw = r.read().decode()
    try:
        b = json.loads(raw)
    except ValueError:
        b = raw[:200]
    if isinstance(b, dict) and "error_report_id" in b:
        b["error_report_id"] = "<masked>"
    return r.status, b, r.headers


ok = bad = rust_n = 0
for f, op, doc, vs in ops():
    for label, v in [("no variables", {}), (f"{vs[0]}=true", {vs[0]: True})]:
        rs, rb, _ = post(rails, S["teacher_pid"], op, doc, v)
        us, ub, uh = post(rust, S["teacher_pid"], op, doc, v)
        by = rust_served(uh)
        rust_n += bool(by)
        if rs != us or rb != ub:
            bad += 1
            print(f"DIFF {f} {op} {label}: rails={rs} rust={us} by_rust={by}")
            for line in paths(rb, ub)[:10]:
                print("  ", line)
        else:
            ok += 1
            print(f"OK   {f} {op} {label} ({rs}) by_rust={by} {json.dumps(rb)[:110]}")
print(f"SUMMARY: {ok}/{ok + bad} identical, {rust_n} served by Rust")
sys.exit(1 if bad else 0)
