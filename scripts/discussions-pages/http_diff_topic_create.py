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
    # announcements list by type, so Rust's row sits one position after Rails'
    if isinstance(d, dict) and d.get("is_announcement"):
        d = {**d, "position": "<pos>"}
    t = json.dumps(d).replace(f"/discussion_topics/{tid}", "/discussion_topics/<id>").replace(f"_{tid}", "_<id>").replace(f'"discussion_topic_id": {tid}', '"discussion_topic_id": "<id>"')
    d = json.loads(t)
    if isinstance(d, dict):
        d["id"] = "<id>"
        # each side's assignment is its own row: its ids, list position, random
        # secure_params JWT and lti_context_id are setup noise
        if isinstance(d.get("assignment"), dict):
            d["assignment"] = {k: v for k, v in d["assignment"].items()
                               if k not in ("id", "position", "secure_params", "lti_context_id", "discussion_topic", "html_url", "submissions_download_url", "speed_grader_url")}
        if d.get("assignment_id"):
            d["assignment_id"] = "<aid>"
    return d


CASES = [
    ("create_published_teacher", "teacher", {"title": "Pub", "message": "<p>m</p>", "published": True}),
    ("create_published_student", "student", {"title": "Stu", "message": "<p>s</p>"}),
    ("create_section_specific", "teacher", {"title": "Sec", "message": "<p>x</p>", "published": True, "specific_sections": str(s.get("section_id", ""))}),
]
CASES = [cs for cs in CASES if cs[0] != "create_section_specific" or s.get("section_id")]
# `Announcement` rows: its own lock, draft and message rules
ANN = [
    ("announcement_teacher", "teacher", {"title": "Ann", "message": "test <b>message</b>", "is_announcement": True, "published": True}),
    ("announcement_lock_comment", "teacher", {"title": "Ann L", "message": "<p>l</p>", "is_announcement": True, "lock_comment": True, "discussion_type": "threaded", "require_initial_post": True}),
    ("announcement_draft_400", "teacher", {"title": "Ann D", "message": "<p>d</p>", "is_announcement": True, "published": "false"}),
    ("announcement_blank_message_400", "teacher", {"title": "Ann B", "is_announcement": True}),
    ("announcement_by_student_is_topic", "student", {"title": "Ann S", "message": "<p>s</p>", "is_announcement": True}),
]
# graded: `apply_assignment_parameters` after the save (bare create, then update)
GRADED = [
    ("create_graded", "teacher", {"title": "Gr", "message": "<p>g</p>", "published": True, "assignment": {"points_possible": 5}}),
    ("create_graded_draft", "teacher", {"title": "Gr D", "message": "<p>d</p>", "assignment": {"set_assignment": "1", "points_possible": "3"}}),
    ("create_graded_off", "teacher", {"title": "Gr O", "message": "<p>o</p>", "published": True, "assignment": {"set_assignment": "0"}}),
]
CASES = CASES[:2] + ANN + GRADED + CASES[2:]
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
    if sa != sb:
        print("    rails:", json.dumps(ba)[:400], "\n    rust:", json.dumps(bb)[:400])
    elif not same and isinstance(ba, dict) and isinstance(bb, dict):
        na, nb = norm(ba, ta), norm(bb, tb)
        for k in sorted(set(na) | set(nb)):
            va, vb = na.get(k), nb.get(k)
            if va != vb and isinstance(va, dict) and isinstance(vb, dict):
                print("   ", k, [(x, va.get(x), vb.get(x)) for x in sorted(set(va) | set(vb)) if va.get(x) != vb.get(x)][:8])
            elif va != vb:
                print("   ", k, "\n      rails:", json.dumps(va)[:900], "\n      rust: ", json.dumps(vb)[:900])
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
# moving a section-specific topic to another section drops the student's stream item
if s.get("section_id") and ids:
    ta, tb = ids[-1].split(":")
    sa, ba = put(rails, f"/api/v1/courses/{c}/discussion_topics/{ta}", "teacher", {"specific_sections": str(s["other_section_id"])})
    sb, bb = put(rust, f"/api/v1/courses/{c}/discussion_topics/{tb}", "teacher", {"specific_sections": str(s["other_section_id"])})
    same = sa == sb and norm(ba, int(ta)) == norm(bb, int(tb))
    ok += same
    total += 1
    print("SAME" if same else "DIFF", "move_sections_clears_stream", sa, sb)
# delaying a published topic keeps its stream items; delaying an announcement clears them
import datetime
later = (datetime.datetime.fromisoformat(s["now"].replace("Z", "+00:00")) + datetime.timedelta(days=7)).strftime("%Y-%m-%dT%H:%M:%SZ")
for label, idx in (("delay_topic_keeps_stream", -1), ("delay_announcement_clears_stream", 2)):
    if len(ids) > max(idx, 2):
        ta, tb = ids[idx].split(":")
        sa, ba = put(rails, f"/api/v1/courses/{c}/discussion_topics/{ta}", "teacher", {"delayed_post_at": later})
        sb, bb = put(rust, f"/api/v1/courses/{c}/discussion_topics/{tb}", "teacher", {"delayed_post_at": later})
        same = sa == sb and norm(ba, int(ta)) == norm(bb, int(tb))
        ok += same
        total += 1
        print("SAME" if same else "DIFF", label, sa, sb)
        if sa != sb:
            print("    rails:", json.dumps(ba)[:300], "\n    rust:", json.dumps(bb)[:300])
# a non-content update of a module-locked topic drops its locked users' stream items
if s.get("ml_a"):
    ta, tb = s["ml_a"], s["ml_b"]
    sa, ba = put(rails, f"/api/v1/courses/{c}/discussion_topics/{ta}", "teacher", {"allow_rating": True})
    sb, bb = put(rust, f"/api/v1/courses/{c}/discussion_topics/{tb}", "teacher", {"allow_rating": True})
    # each side's topic is its own setup row ("MLA" / "MLB")
    retitle = lambda v: {**v, "title": "ML"} if isinstance(v, dict) else v
    same = sa == sb and retitle(norm(ba, int(ta))) == retitle(norm(bb, int(tb)))
    ok += same
    total += 1
    print("SAME" if same else "DIFF", "module_locked_clears_stream", sa, sb)
    if not same:
        na, nb = norm(ba, int(ta)), norm(bb, int(tb))
        print("   ", [(k, str(na.get(k))[:200], str(nb.get(k))[:200]) for k in sorted(set(na) | set(nb)) if na.get(k) != nb.get(k)] if isinstance(na, dict) else (str(ba)[:400], str(bb)[:400]))
    ids.append(f"{ta}:{tb}")
print(f"{ok} of {total} identical")
print("IDS " + " ".join(ids))
