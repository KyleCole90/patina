#!/usr/bin/env python3
"""Gate 1 HTTP parity for item 2: New Quizzes (quiz_lti) in modules add_item & HTML/info."""
import json, re, sys, urllib.error, urllib.parse, urllib.request

rails, rust = sys.argv[1].rstrip("/"), sys.argv[2].rstrip("/")
S = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
U, c, ma, mb, nq, asg = S["users"], S["course"], S["ma"], S["mb"], S["nq_id"], S["asg_id"]


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


opener = urllib.request.build_opener(NoRedirect())


def req(base, method, path, who, form=None, accept="application/json"):
    h = {"Host": "127.0.0.1:3000", "Accept": accept, "X-Canvas-Test-Reset": "1"}
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(U[who]["pseudonym"])
    data = None
    if form is not None:
        data = urllib.parse.urlencode(form).encode()
        h["Content-Type"] = "application/x-www-form-urlencoded"
    try:
        r = opener.open(urllib.request.Request(base + path, data=data, headers=h, method=method), timeout=60)
        return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


def norm(o):
    if isinstance(o, dict):
        return {k: ("<N>" if k in ("id", "created_at", "updated_at", "context_module_id") else norm(v))
                for k, v in o.items()}
    if isinstance(o, list):
        return [norm(x) for x in o]
    return o


same = diff = 0

# 1. POST add_item (teacher NQ quiz, teacher regular asg, refused student, refused outsider, unauth)
post_cases = [
    ("teacher_nq", "teacher", {"item[type]": "assignment", "item[id]": str(nq), "item[title]": "An NQ Quiz"}),
    ("teacher_asg", "teacher", {"item[type]": "assignment", "item[id]": str(asg)}),
    ("refused_student", "student", {"item[type]": "assignment", "item[id]": str(nq)}),
    ("refused_outsider", "outsider", {"item[type]": "assignment", "item[id]": str(nq)}),
    ("refused_unauth", None, {"item[type]": "assignment", "item[id]": str(nq)}),
]
for label, who, form in post_cases:
    a = req(rails, "POST", f"/courses/{c}/modules/{ma}/items", who, form)
    b = req(rust, "POST", f"/courses/{c}/modules/{mb}/items", who, form)
    try:
        ja, jb = norm(json.loads(a[2])), norm(json.loads(b[2]))
    except ValueError:
        ja, jb = a[2], b[2]
    ok = a[0] == b[0] and a[1] == b[1] and ja == jb
    if label == "teacher_nq":
        ok = ok and isinstance(ja, dict) and ja.get("content_tag", {}).get("quiz_lti") is True
    if ok:
        same += 1
        print(f"same POST {label} status={a[0]}" + (f" quiz_lti={ja['content_tag']['quiz_lti']}" if label == "teacher_nq" else ""))
    else:
        diff += 1
        print(f"DIFF POST {label}\n  rails {a[0]} {a[1]} {str(ja)[:600]}\n  rust  {b[0]} {b[1]} {str(jb)[:600]}")

# 2. GET /courses/:c/modules/items/assignment_info (teacher, student, refused outsider)
for who in ("teacher", "student", "outsider"):
    a = req(rails, "GET", f"/courses/{c}/modules/items/assignment_info", who)
    b = req(rust, "GET", f"/courses/{c}/modules/items/assignment_info", who)
    try:
        ja, jb = json.loads(a[2]), json.loads(b[2])
    except ValueError:
        ja, jb = a[2], b[2]
    if a[0] == b[0] and a[1] == b[1] and ja == jb:
        same += 1
        print(f"same GET assignment_info who={who} status={a[0]}")
    else:
        diff += 1
        print(f"DIFF GET assignment_info who={who}\n  rails {a[0]} {str(ja)[:400]}\n  rust  {b[0]} {str(jb)[:400]}")

# 3. GET /courses/:c/modules HTML: verify quiz dialog & lti-quiz icon class parity
for who in ("teacher", "student", "outsider"):
    a = req(rails, "GET", f"/courses/{c}/modules", who, accept="text/html")
    b = req(rust, "GET", f"/courses/{c}/modules", who, accept="text/html")
    ha, hb = a[2].decode("utf-8", "replace"), b[2].decode("utf-8", "replace")
    ca, cb = ha.count("lti-quiz"), hb.count("lti-quiz")
    qa, qb = ("An NQ Quiz" in ha), ("An NQ Quiz" in hb)
    if a[0] == b[0] and ca == cb and qa == qb:
        same += 1
        print(f"same GET modules HTML who={who} status={a[0]} lti-quiz={ca}")
    else:
        diff += 1
        print(f"DIFF GET modules HTML who={who} status={a[0]}/{b[0]} lti-quiz={ca}/{cb} nq_in_html={qa}/{qb}")

print(f"{same}/{same + diff} identical")
sys.exit(1 if diff else 0)
