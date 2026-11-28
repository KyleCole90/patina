#!/usr/bin/env python3
"""Gate 1: conversation stream items written by Rails (side a) vs Rust (side b)."""
import json, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def post(base, side, path, pairs):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "Content-Type": "application/x-www-form-urlencoded",
         "X-Canvas-Test-Pseudonym": str(s[side]["sender_p"])}
    r = urllib.request.Request(base + path, data=urllib.parse.urlencode(pairs).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_14", "-Atc", q],
                          capture_output=True, text=True).stdout.strip()
def snapshot(side, conv_id):
    users = s[side]["users"]
    data = psql(f"select data from stream_items where asset_type='Conversation' and asset_id={conv_id}")
    inst = psql(f"select user_id, hidden, coalesce(workflow_state,'nil'), context_type, context_id from stream_item_instances si join stream_items i on i.id=si.stream_item_id where i.asset_type='Conversation' and i.asset_id={conv_id} order by user_id")
    m = {str(u): f"<u{i}>" for i, u in enumerate(users)}
    m[str(s[side]["course"])] = "<course>"
    m[str(conv_id)] = "<conv>"
    def norm(t):
        t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ Z", "<time>", t)
        t = re.sub(r"\b\d+\b", lambda x: m.get(x.group(0), x.group(0)), t)
        return re.sub(r"(id: )\d+", r"\1<n>", t).replace(" a\n", " X\n").replace(" b\n", " X\n").replace("SIa", "SIX").replace("SIb", "SIX")
    return norm(data), norm(inst)
same = 0
cases = 0
for label, extra in [("create group conversation", [("group_conversation", "true"), ("subject", "Hi")]),
                     ("create private conversation", [])]:
    cases += 1
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        recips = s[side]["recips"] if extra else s[side]["recips"][:1]
        st, body = post(base, side, "/api/v1/conversations",
                        [("recipients[]", str(r)) for r in recips] + [("body", f"hello {label}")] + extra)
        conv = json.loads(body)[0]["id"]
        st2, _ = post(base, side, f"/api/v1/conversations/{conv}/add_message", [("body", "second")])
        res[side] = (st, st2, snapshot(side, conv))
    ok = res["a"] == res["b"]
    same += ok
    print(("SAME " if ok else "DIFF ") + label + f" statuses {res['a'][:2]}")
    if not ok:
        print("RAILS\n", res["a"][2][0], res["a"][2][1], "\nRUST\n", res["b"][2][0], res["b"][2][1], res["b"][:2])
print(f"{same}/{cases} identical")
