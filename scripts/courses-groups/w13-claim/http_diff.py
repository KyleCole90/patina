#!/usr/bin/env python3
"""Gate 1 for courses#show on a created course, which Rails claims on the
first view (`@context.claim if @context.created?`) before checking rights:
a teacher, and a student whose "Not Yet Available" 401 stays on Rails,
each viewing their own twin course. Compares status, the page DOM and ENV
(ids normalized), and the course's workflow state and whether its
enrollments and users were touched. Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup, norm
HERE = os.path.dirname(os.path.abspath(__file__))

def state(ids):
    code = f'''c = Course.find({ids["course"]})
puts JSON.generate([c.workflow_state, Enrollment.where(course_id: c.id).all? {{ |e| e.updated_at.year > 2001 }},
  User.where(id: Enrollment.where(course_id: c.id).select(:user_id)).all? {{ |u| u.updated_at.year > 2001 }}])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return json.loads(out.strip().splitlines()[-1])

def ids_norm(lines, ids):
    """The twins differ in ids, uuids, cache keys and anonymous ids."""
    text = "\n".join(lines)
    text = re.sub(r"[0-9a-f]{64,}", "<hash>", text)
    text = re.sub(r"[A-Za-z0-9]{40}", "<uuid>", text)
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ", "<time>", text)
    text = re.sub(rf"(?<!\d){ids['course']}(?!\d)", "<course>", text)
    text = re.sub(r"\d{4,}", "<id>", text)
    text = re.sub(r'"anonymous_id": "[^"]*"', '"anonymous_id": "<a>"', text)
    return text.splitlines()

ok = total = 0
for who in ("teacher", "student"):
    s = setup(f"{HERE}/setup.rb")
    a = pagediff.get(RAILS, f"/courses/{s['rails']['course']}", s["rails"][who])
    b = pagediff.get(RUST, f"/courses/{s['rust']['course']}", s["rust"][who])
    la, lb = ids_norm(norm(a[2]), s["rails"]), ids_norm(norm(b[2]), s["rust"])
    sa, sb = state(s["rails"]), state(s["rust"])
    served = who == "teacher"  # the enrolled student's "Not Yet Available" 401 stays on Rails
    good = a[0] == b[0] and la == lb and sa == sb and b[3] == served
    total += 1
    ok += good
    print(("same " if good else "DIFF ") + f"{who} ({'rust' if b[3] else 'fallback'}) status={a[0]} state={sb}")
    if not good:
        import difflib
        print("  rails", a[0], sa, "\n  rust ", b[0], sb)
        print("\n".join(list(difflib.unified_diff(la, lb, lineterm="", n=1))[:30]))
print(f"{ok}/{total} identical")
sys.exit(ok != total)
