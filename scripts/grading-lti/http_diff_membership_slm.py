#!/usr/bin/env python3
"""Gate 1: group membership create/move runs update_cached_due_dates."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def q(sql):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_13",
                           "-Atc", sql], capture_output=True, text=True).stdout.strip()


def send(base, tw, method, path, form):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(tw["p"])}
    req = urllib.request.Request(base + path, data=urllib.parse.urlencode(form, doseq=True).encode(), headers=h, method=method)
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    for k in ("ga", "gb", "s1", "s2"):
        b = re.sub(rf"\b{tw[k]}\b", k.upper(), b)
    return r.status, re.sub(r"\b\d{4,}\b", "N", b)


def post(base, tw, group, uid):
    h = {"Host": "www.example.com", "X-Canvas-Test-Reset": "1", "Accept": "application/json",
         "Content-Type": "application/x-www-form-urlencoded", "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
         "X-Canvas-Test-Pseudonym": str(tw["p"])}
    req = urllib.request.Request(f"{base}/api/v1/groups/{tw[group]}/memberships",
                                 data=urllib.parse.urlencode({"user_id": tw[uid]}).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    b = r.read().decode()
    for k in ("ga", "gb", "s1", "s2"):
        b = re.sub(rf"\b{tw[k]}\b", k.upper(), b)
    return r.status, re.sub(r"\b\d{4,}\b", "N", b)


def rows(tw):
    cid = tw["course_id"]
    sub = q(f"""select string_agg(concat_ws(',', u.name, a.title, s.workflow_state, round(extract(epoch from (s.cached_due_date - a.due_at)) / 3600), s.grading_period_id,
                  (s.updated_at > now() - interval '1 minute')), '|' order by u.name, a.title)
               from submissions s join assignments a on a.id = s.assignment_id join users u on u.id = s.user_id
               where a.context_id = {cid}""")
    asg = q(f"select string_agg(title || ':' || (updated_at > now() - interval '20 seconds')::text, ',' order by title) from assignments where context_id = {cid}")
    mem = q(f"""select string_agg(concat_ws(',', g.name, u.name, gm.workflow_state, gm.moderator), '|' order by g.name, u.name)
               from group_memberships gm join groups g on g.id = gm.group_id join users u on u.id = gm.user_id
               where g.context_id = {cid}""")
    return sub, asg, mem


def act(base, tw, name, g, u):
    if name == "leave":
        return send(base, tw, "DELETE", f"/api/v1/groups/{tw[g]}/users/{tw[u]}", {})
    if name == "bulk_remove":
        return send(base, tw, "DELETE", f"/api/v1/groups/{tw[g]}/users", {"user_ids[]": [tw[u]]})
    return post(base, tw, g, u)


cases = [("join", "ga", "s1"), ("move", "gb", "s2"), ("leave", "ga", "s1"), ("bulk_remove", "gb", "s2")]
same = total = 0
for name, g, u in cases:
    a, b = act(rails, s["r"], name, g, u), act(rust, s["u"], name, g, u)
    total += 2
    same += a == b
    if a != b:
        print(f"DIFF {name} response\n  rails {a}\n  rust  {b}")
    x, y = rows(s["r"]), rows(s["u"])
    same += x == y
    if x != y:
        for i, (p, q2) in enumerate(zip(x, y)):
            if p != q2:
                print(f"DIFF {name} rows[{i}]\n  rails {p[:700]}\n  rust  {q2[:700]}")
print(f"{same} of {total} identical")
sys.exit(0 if same == total else 1)
