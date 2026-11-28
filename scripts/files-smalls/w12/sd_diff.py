#!/usr/bin/env python3
"""Gate 1: conversation delete and remove_messages refresh the stream item (Rails side a, Rust side b)."""
import json, re, subprocess, sys, urllib.error, urllib.parse, urllib.request
rails, rust, setup = sys.argv[1:4]
s = json.load(open(setup))
def req(base, side, method, path, pairs=None):
    h = {"Host": "127.0.0.1:3000", "Accept": "application/json", "X-Canvas-Test-Pseudonym": str(s[side]["sender_p"])}
    data = None
    if pairs is not None:
        h["Content-Type"] = "application/x-www-form-urlencoded"
        data = urllib.parse.urlencode(pairs).encode()
    r = urllib.request.Request(base + path, data=data, headers=h, method=method)
    try:
        r = urllib.request.urlopen(r, timeout=30)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.read().decode()
def psql(q):
    return subprocess.run(["docker", "exec", "canvas-lms-postgres-1", "psql", "-U", "postgres", "-d", "canvas_test_14", "-Atc", q], capture_output=True, text=True).stdout.strip()
def snap(side, conv):
    m = {str(u): f"<u{i}>" for i, u in enumerate(s[side]["users"])}
    m[str(s[side]["course"])] = "<course>"; m[str(conv)] = "<conv>"
    data = psql(f"select data from stream_items where asset_type='Conversation' and asset_id={conv}")
    inst = psql(f"select user_id, coalesce(workflow_state,'nil') from stream_item_instances si join stream_items i on i.id=si.stream_item_id where i.asset_type='Conversation' and i.asset_id={conv} order by user_id")
    cmp_ = psql(f"select cmp.user_id, coalesce(cmp.workflow_state,'nil') from conversation_message_participants cmp join conversation_messages cm on cm.id=cmp.conversation_message_id where cm.conversation_id={conv} order by cm.id, cmp.user_id")
    norm = lambda t: re.sub(r"\b\d+\b", lambda x: m.get(x.group(0), "<n>"), re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ Z", "<t>", t)).replace(" a\n", " X\n").replace(" b\n", " X\n").replace("SIa", "SIX").replace("SIb", "SIX")
    return norm(data), norm(inst), norm(cmp_)
same = 0
cases = 0
for label in ["delete conversation", "remove one message", "remove last human message"]:
    cases += 1
    res = {}
    for side, base in (("a", rails), ("b", rust)):
        st, body = req(base, side, "POST", "/api/v1/conversations", [("recipients[]", str(r)) for r in s[side]["recips"]] + [("body", "first"), ("group_conversation", "true"), ("subject", "S")])
        conv = json.loads(body)[0]["id"]
        st2, body2 = req(base, side, "POST", f"/api/v1/conversations/{conv}/add_message", [("body", "second")])
        msgs = json.loads(body2)["messages"]
        if label == "delete conversation":
            st3, _ = req(base, side, "DELETE", f"/api/v1/conversations/{conv}")
        elif label == "remove one message":
            st3, _ = req(base, side, "POST", f"/api/v1/conversations/{conv}/remove_messages", [("remove[]", str(msgs[0]["id"]))])
        else:
            all_ids = [m["id"] for m in json.loads(req(base, side, "GET", f"/api/v1/conversations/{conv}")[1])["messages"]]
            st3, _ = req(base, side, "POST", f"/api/v1/conversations/{conv}/remove_messages", [("remove[]", str(i)) for i in all_ids])
        res[side] = (st, st2, st3, snap(side, conv))
    ok = res["a"] == res["b"]
    same += ok
    print(("SAME " if ok else "DIFF ") + label + f" {res['a'][:3]}")
    if not ok:
        print("RAILS", res["a"], "\nRUST ", res["b"])
print(f"{same}/{cases} identical")
