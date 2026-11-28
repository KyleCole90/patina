#!/usr/bin/env python3
"""Gate 1 for creating a published topic (discussion_topic#create active streams):
posts the same topic to Rails and Rust, compares the JSON with ids normalized, and
prints both topic ids for the .sh to compare stream items and participants."""
import json, re, sys, urllib.request, urllib.error

rails, rust = sys.argv[1], sys.argv[2]
s = json.load(sys.stdin if sys.argv[3] == "-" else open(sys.argv[3]))
c = s["course_id"]


def post(base, path, who, payload):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    r_obj = urllib.request.Request(base + path, data=json.dumps(payload).encode(), headers=h, method="POST")
    try:
        r = urllib.request.urlopen(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, json.loads(r.read().decode() or "null")


def put(base, path, who, payload):
    h = {
        "Host": "www.example.com",
        "Accept": "application/json",
        "Content-Type": "application/json",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Now": s["now"],
        "X-Canvas-Test-Time-Frozen": "1",
        "X-Canvas-Test-Pseudonym": str(s[who]),
    }
    r_obj = urllib.request.Request(base + path, data=json.dumps(payload).encode(), headers=h, method="PUT")
    try:
        r = urllib.request.urlopen(r_obj, timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, json.loads(r.read().decode() or "null")


def norm(d, tid):
    t = json.dumps(d).replace(f"/discussion_topics/{tid}", "/discussion_topics/<id>").replace(f"_{tid}", "_<id>")
    d = json.loads(t)
    if isinstance(d, dict):
        d["id"] = "<id>"
    return d


CASES = [
    ("create_published_teacher", "teacher", {"title": "Pub", "message": "<p>m</p>", "published": True}),
    ("create_published_student", "student", {"title": "Stu", "message": "<p>s</p>"}),
    ("create_section_specific", "teacher", {"title": "Sec", "message": "<p>x</p>", "published": True, "specific_sections": str(s.get("section_id", ""))}),
]
CASES = [cs for cs in CASES if cs[0] != "create_section_specific" or s.get("section_id")]
ok = 0
ids = []
for name, who, payload in CASES:
    sa, ba = post(rails, f"/api/v1/courses/{c}/discussion_topics", who, payload)
    sb, bb = post(rust, f"/api/v1/courses/{c}/discussion_topics", who, payload)
    ta = ba.get("id") if isinstance(ba, dict) else None
    tb = bb.get("id") if isinstance(bb, dict) else None
    same = sa == sb and norm(ba, ta) == norm(bb, tb)
    ok += same
    print("SAME" if same else "DIFF", name, sa, sb)
    if not same and isinstance(ba, dict) and isinstance(bb, dict):
        na, nb = norm(ba, ta), norm(bb, tb)
        print("   ", [(k, na.get(k), nb.get(k)) for k in sorted(set(na) | set(nb)) if na.get(k) != nb.get(k)][:8])
    if ta and tb:
        ids.append(f"{ta}:{tb}")
# unpublishing the first pair clears its stream items (`clear_non_applicable_stream_items`)
total = len(CASES)
if ids:
    ta, tb = ids[0].split(":")
    sa, ba = put(rails, f"/api/v1/courses/{c}/discussion_topics/{ta}", "teacher", {"published": False})
    sb, bb = put(rust, f"/api/v1/courses/{c}/discussion_topics/{tb}", "teacher", {"published": False})
    same = sa == sb and norm(ba, int(ta)) == norm(bb, int(tb))
    ok += same
    total += 1
    print("SAME" if same else "DIFF", "unpublish_clears_stream", sa, sb)
if len(ids) > 1:
    ta, tb = ids[1].split(":")
    sa, ba = put(rails, f"/api/v1/courses/{c}/discussion_topics/{ta}", "teacher", {"title": "Stu Edited"})
    sb, bb = put(rust, f"/api/v1/courses/{c}/discussion_topics/{tb}", "teacher", {"title": "Stu Edited"})
    same = sa == sb and norm(ba, int(ta)) == norm(bb, int(tb))
    ok += same
    total += 1
    print("SAME" if same else "DIFF", "edit_published_regenerates_stream", sa, sb)
print(f"{ok} of {total} identical")
print("IDS " + " ".join(ids))
