#!/usr/bin/env python3
"""Gate 1 for version yaml with attachment_associations: the same requests go
to Rails (twin "rails") and Rust (twin "rust"); responses and the twins' rows
(assignments, versions, attachment_associations) are compared with the twins'
ids swapped for names. Usage: http_diff.py RAILS RUST FIXTURES_JSON DB"""
import json, os, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "../.."))
from served import rust_served

rails, rust, fx, db = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3])), sys.argv[4]
TS = re.compile(r"\d{4}-\d\d-\d\d[ T]\d\d:\d\d:\d\d(\.\d+)?( ?Z|[+-]\d\d:?\d\d)?")

def sql(q):
    out = subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", db, "-Atc", q],
                         check=True, capture_output=True, text=True).stdout
    return out

def normalize(text):
    """`new_positions` is a hash Rails builds from rows read without ORDER BY:
    its key order differs between two Rails runs, so it is compared sorted."""
    try:
        j = json.loads(text)
    except ValueError:
        return text
    if isinstance(j, dict) and isinstance(j.get("new_positions"), dict):
        j["new_positions"] = dict(sorted(j["new_positions"].items()))
        return json.dumps(j, separators=(",", ":"))
    return text

def send(base, method, path, body, who):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "Content-Type": "application/json"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(fx[who])
    data = json.dumps(body).encode() if body is not None else None
    try:
        r = urllib.request.urlopen(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=90)
        return r.status, normalize(r.read().decode()), r.headers
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), e.headers

created = {"rails": [], "rust": []}
tags = {"rails": [], "rust": []}

def names(side):
    ids = {str(v): f"<{k}>" for k, v in fx[side].items()}
    for i, n in enumerate(created[side]):
        ids[str(n)] = f"<new{i}>"
    for i, n in enumerate(tags[side]):
        ids[str(n)] = f"<newtag{i}>"
    return ids

def scrub(side, text):
    text = TS.sub("T", text)
    for n, name in sorted(names(side).items(), key=lambda x: -len(x[0])):
        text = re.sub(rf"(?<![\d.]){n}(?![\d.])", name, text)
    text = re.sub(r'"(secure_params|lti_context_id)":"[^"]*"', r'"\1":"X"', text)
    text = re.sub(r"lti_context_id: '?[0-9a-f-]{36}'?", "lti_context_id: X", text)
    text = re.sub(r"(?<=[\"/])[0-9a-f]{8}-[0-9a-f-]{27}", "UUID", text)
    return text

def asg_ids(side):
    return [fx[side][k] for k in ("keep", "relink", "doomed")] + created[side]

def state(side):
    ids = ",".join(map(str, asg_ids(side)))
    q = lambda s: sql(s).strip()
    course = fx[side]["course"]
    a = q(f"SELECT json_agg(t ORDER BY title) FROM (SELECT title, workflow_state, description, points_possible, muted, due_at, unlock_at, lock_at, "
          f"settings::text, ab_guid::text FROM assignments WHERE context_type = 'Course' AND context_id = {course}) t")
    v = q(f"SELECT json_agg(json_build_object('a', versionable_id, 'n', number, 'yaml', yaml) ORDER BY versionable_id, number) "
          f"FROM versions WHERE versionable_type = 'Assignment' AND versionable_id IN (SELECT id FROM assignments WHERE context_type = 'Course' AND context_id = {course})")
    aa = q(f"SELECT json_agg(json_build_object('c', context_id, 'att', attachment_id, 'u', user_id, 'cc', context_concern) "
           f"ORDER BY context_id, attachment_id) FROM attachment_associations WHERE context_type = 'Assignment' AND context_id IN ({ids})")
    return scrub(side, a), scrub(side, v), scrub(side, aa)

def ff(side, s):
    return s.format(**fx[side])

steps = [
    ("update, no description change (AA in yaml)", "PUT", "/api/v1/courses/{course}/assignments/{keep}",
     {"assignment": {"points_possible": 7}}, "teacher"),
    ("update relinks description", "PUT", "/api/v1/courses/{course}/assignments/{relink}",
     {"assignment": {"description": '<p><a href="/courses/{course}/files/{f1}/download">f1</a> <a href="/courses/{course}/files/{f2}/download">f2</a></p>'}}, "teacher"),
    ("create with linked file", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "AA created", "points_possible": 3, "submission_types": ["online_text_entry"], "published": True,
                     "description": '<p><a href="/courses/{course}/files/{f2}/download">f2</a></p>'}}, "teacher"),
    ("update due_at (due_at leads)", "PUT", "/api/v1/courses/{course}/assignments/{keep}",
     {"assignment": {"due_at": "2031-01-02T03:04:00Z"}}, "teacher"),
    ("duplicate with AA", "POST", "/api/v1/courses/{course}/assignments/{relink}/duplicate", {}, "teacher"),
    ("student duplicate refused", "POST", "/api/v1/courses/{course}/assignments/{relink}/duplicate", {}, "student"),
    ("module item duplicate with AA", "POST", "/api/v1/courses/{course}/modules/items/{tag}/duplicate", {}, "teacher"),
    ("student module item duplicate refused", "POST", "/api/v1/courses/{course}/modules/items/{tag}/duplicate", {}, "student"),
    ("create unlock after due", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "D1", "unlock_at": "2031-01-05T00:00:00Z", "due_at": "2031-01-02T00:00:00Z"}}, "teacher"),
    ("create due after lock", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "D2", "due_at": "2031-01-05T00:00:00Z", "lock_at": "2031-01-02T00:00:00Z"}}, "teacher"),
    ("create unlock after lock, no due", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "D3", "unlock_at": "2031-01-05T00:00:00Z", "lock_at": "2031-01-02T00:00:00Z"}}, "teacher"),
    ("create due after lock within the minute", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "D4", "due_at": "2031-01-02T10:00:50Z", "lock_at": "2031-01-02T10:00:10Z"}}, "teacher"),
    ("update unlock after due", "PUT", "/api/v1/courses/{course}/assignments/{keep}",
     {"assignment": {"unlock_at": "2031-02-05T00:00:00Z"}}, "teacher"),
    ("update due after lock", "PUT", "/api/v1/courses/{course}/assignments/{keep}",
     {"assignment": {"lock_at": "2030-02-05T00:00:00Z"}}, "teacher"),
    ("update unlock after lock, no due", "PUT", "/api/v1/courses/{course}/assignments/{relink}",
     {"assignment": {"unlock_at": "2031-01-05T00:00:00Z", "lock_at": "2031-01-02T00:00:00Z"}}, "teacher"),
    ("student bad dates refused", "PUT", "/api/v1/courses/{course}/assignments/{keep}",
     {"assignment": {"unlock_at": "2031-02-05T00:00:00Z"}}, "student"),
    ("logged out bad dates refused", "POST", "/api/v1/courses/{course}/assignments",
     {"assignment": {"name": "D5", "unlock_at": "2031-01-05T00:00:00Z", "due_at": "2031-01-02T00:00:00Z"}}, None),
    ("destroy with AA", "DELETE", "/api/v1/courses/{course}/assignments/{doomed}", None, "teacher"),
    ("student update refused", "PUT", "/api/v1/courses/{course}/assignments/{keep}", {"assignment": {"points_possible": 9}}, "student"),
    ("logged out update refused", "PUT", "/api/v1/courses/{course}/assignments/{keep}", {"assignment": {"points_possible": 9}}, None),
    ("student create refused", "POST", "/api/v1/courses/{course}/assignments", {"assignment": {"name": "nope"}}, "student"),
]

def fmt_body(side, b):
    if b is None:
        return None
    text = json.dumps(b)
    for k, v in fx[side].items():
        text = text.replace("{" + k + "}", str(v))
    return json.loads(text)

ok = served = 0
for name, method, path, body, who in steps:
    a = send(rails, method, ff("rails", path), fmt_body("rails", body), who)
    b = send(rust, method, ff("rust", path), fmt_body("rust", body), who)
    by_rust = rust_served(b[2])
    served += bool(by_rust)
    for side, r in (("rails", a), ("rust", b)):
        try:
            j = json.loads(r[1])
            if method == "POST" and r[0] < 300 and isinstance(j, dict) and isinstance(j.get("content_tag"), dict):
                created[side].append(j["content_tag"]["content_id"])
                tags[side].append(j["content_tag"]["id"])
            elif method == "POST" and r[0] < 300 and isinstance(j, dict) and isinstance(j.get("id"), int):
                created[side].append(j["id"])
        except ValueError:
            pass
    na, nb = scrub("rails", a[1]), scrub("rust", b[1])
    same = a[0] == b[0] and na == nb
    ok += same
    print(f"{'ok  ' if same else 'DIFF'} {name} ({a[0]}/{b[0]}) served_by_rust={by_rust}")
    if not same:
        try:
            ja, jb = json.loads(a[1]), json.loads(b[1])
            ja, jb = ja.get("content_tag", ja), jb.get("content_tag", jb)
            for k in sorted(set(ja) | set(jb)):
                if k in ("secure_params", "lti_context_id"):
                    continue  # random per run (rule 3): differs between two Rails runs too
                va, vb = scrub("rails", json.dumps(ja.get(k))), scrub("rust", json.dumps(jb.get(k)))
                if va != vb:
                    print(f"  {k}: rails={va[:300]} rust={vb[:300]}")
        except (ValueError, AttributeError, TypeError):
            print("  rails:", na[:600]); print("  rust: ", nb[:600])
sa, sb = state("rails"), state("rust")
db_same = sa == sb
for label, x, y in zip(("assignments", "versions", "attachment_associations"), sa, sb):
    if x != y:
        print(f"DB DIFF {label}")
        import difflib
        for line in list(difflib.unified_diff(x.replace("\\n", "\n").splitlines(), y.replace("\\n", "\n").splitlines(), lineterm=""))[:60]:
            print("  " + line)
print(f"{ok} of {len(steps)} responses identical; {served} served by Rust; DB {'identical' if db_same else 'DIFF'}")
sys.exit(0 if ok == len(steps) and db_same else 1)
