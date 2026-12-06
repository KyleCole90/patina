#!/usr/bin/env python3
"""w18 graphql-args gate 1. Args: rails rust setup.json variants.jsonl [op filter]
For every document Rust serves (variants.py), the variable cases graphql-ruby
answers itself: a bad type, null for a non-null, a wrong enum, and for each ID
variable a legacy id, a zero-padded legacy id, a relay id, a relay id of the
wrong type and an id that isn't base64. Each case runs as teacher and logged
out (id cases also as student and outsider) on Rails then Rust; status and
body text must match. Mutations run too: gate1.sh lists the tables written,
and ONLY=rails / ONLY=rust runs one server alone so the two lists compare."""
import base64, json, os, sys, urllib.request, urllib.error
sys.path.insert(0, "rust/scripts")
from served import rust_served
rails, rust, setup, vfile = sys.argv[1:5]
flt = sys.argv[5] if len(sys.argv) > 5 else ""
S = json.load(open(setup))
ONLY = os.environ.get("ONLY", "")
FILL = {"courseId": S["course"], "courseID": S["course"], "userId": S["student_id"], "userID": S["student_id"],
        "studentId": S["student_id"], "studentUserId": S["student_id"], "observedUserId": S["student_id"],
        "assignmentId": S["assignment"], "assignmentLid": S["assignment"], "assignmentID": S["assignment"],
        "submissionId": S["submission"], "submissionID": S["submission"], "discussionTopicId": S["topic"],
        "discussionID": S["topic"], "moduleId": S["module"], "groupId": S["group"], "accountId": S["root"],
        "context": f"course_{S['course']}", "courseContextCode": f"course_{S['course']}",
        "courseIds": [S["course"]], "studentIds": [S["student_id"]], "discussionEntryIds": ["1"],
        "discussionEntryId": "1", "perPage": 5, "discussionPageAmount": 5}
TYPES = {"course": "Course", "user": "User", "student": "User", "observeduser": "User", "assignment": "Assignment",
         "submission": "Submission", "discussiontopic": "DiscussionTopic", "discussion": "Discussion",
         "discussionentry": "DiscussionEntry", "module": "ContextModule", "group": "Group", "account": "Account"}
DEFAULT = {"Int!": 10, "Boolean!": False, "String!": "x", "ISO8601DateTime!": "2026-01-01T00:00:00Z",
           "DateTime!": "2026-01-01T00:00:00Z"}
BAD = {"Int": "abc", "Float": "abc", "Boolean": "yes", "String": 5, "ID": True,
       "ISO8601DateTime": "garbage", "DateTime": "garbage", "JSON": None, "URL": None}

def relay(ty, i): return base64.b64encode(f"{ty}-{i}".encode()).decode()

def type_of(name):
    k = name.lower().removesuffix("ids").removesuffix("id").removesuffix("lid")
    return TYPES.get(k)

def base_vars(V):
    v = {}
    for n, ty in V["vars"]:
        if n in FILL:
            x = FILL[n]
            v[n] = x if isinstance(x, (list, int)) and not ty.startswith("ID") else (str(x) if not isinstance(x, list) else [str(i) for i in x])
        elif ty in DEFAULT: v[n] = DEFAULT[ty]
        elif ty.endswith("!"): return None
    return v

def cases(V):
    v = base_vars(V)
    if v is None: return
    for n, ty in V["vars"]:
        bare = ty.strip("[]!")
        if ty.endswith("!"): yield "null", n, {**v, n: None}, False
        bad = BAD.get(bare, "NOPE_NOT_A_VALUE")  # enums and input objects
        if bad is not None: yield "bad type", n, {**v, n: bad}, False
        ty_name = type_of(n)
        if bare == "ID" and ty_name and n in v and v[n] is not None:
            one = v[n][0] if isinstance(v[n], list) else v[n]
            wrong = "User" if ty_name != "User" else "Course"
            wrap = (lambda x: [x]) if ty.startswith("[") else (lambda x: x)
            for kind, x in (("legacy", one), ("padded", "0" + str(one)), ("relay", relay(ty_name, one)),
                            ("wrong type", relay(wrong, one)), ("not base64", "a")):
                yield kind, n, {**v, n: wrap(x)}, True

users = [("teacher", S["teacher_pid"]), ("logged out", "")]
all_users = users + [("student", S["student_pid"]), ("outsider", S["outsider_pid"])]

def send(base, pid, op, doc, v):
    body = json.dumps({"operationName": op, "query": doc, "variables": v}).encode()
    h = {"Host": "www.example.com", "Content-Type": "application/json", "Accept": "application/json",
         "X-Canvas-Test-Reset": "1", "X-Canvas-Test-Forgery": "0"}
    if pid: h["X-Canvas-Test-Pseudonym"] = str(pid)
    req = urllib.request.Request(f"{base}/api/graphql", data=body, method="POST", headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r: return r.status, r.read().decode(), r.headers
    except urllib.error.HTTPError as e: return e.code, e.read().decode(), e.headers

def norm(b):
    try: v = json.loads(b)
    except Exception: return b
    if isinstance(v, dict) and "error_report_id" in v: v["error_report_id"] = "<id>"
    return json.dumps(v)

ok = bad = served = 0
seen = set()
for line in open(vfile):
    V = json.loads(line)
    if flt not in V["op"]: continue
    # every document kind for the id cases; one per op for the coercion cases
    first = V["op"] not in seen
    seen.add(V["op"])
    for kind, n, v, is_id in cases(V):
        if not is_id and not first: continue
        for who, pid in (all_users if is_id else users):
            if ONLY:
                # one server alone, for the rows it writes (gate1.sh ONLY=rails|rust)
                send(rails if ONLY == "rails" else rust, pid, V["op"], V["doc"], v)
                continue
            rs, rb, _ = send(rails, pid, V["op"], V["doc"], v)
            us, ub, uh = send(rust, pid, V["op"], V["doc"], v)
            by = rust_served(uh)
            served += bool(by)
            label = f"{V['op']} {V['kind']} ${n} {kind} {who} ({'rust' if by else 'rails'})"
            if rs != us or norm(rb) != norm(ub):
                bad += 1; print(f"DIFF {label}: {rs} vs {us}\n  vars  {json.dumps(v)[:200]}\n  rails {norm(rb)[:400]}\n  rust  {norm(ub)[:400]}", flush=True)
            else:
                ok += 1; print(f"OK   {label} {rs} {norm(rb)[:100]}", flush=True)
print(f"SUMMARY: {ok}/{ok + bad} identical, {served} served by Rust")
sys.exit(1 if bad else 0)
