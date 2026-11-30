#!/usr/bin/env python3
"""Gate 1 for courses#update_settings with homeroom_course,
sync_enrollments_from_homeroom and homeroom_course_id (the courses_api_spec
K-5 request, and a homeroom link). Twin K-5 courses; compares status, JSON,
the homeroom columns, settings (as a set) and each audit record's homeroom
entries. Not compared: the settings key order and the audit entries for
other settings (Rails' `changed_settings` reads a partly in-place mutated
hash); Rust's update_settings already differed there before homeroom params
were ported. Usage: http_diff.py SLOT"""
import json, os, re, subprocess, sys, urllib.parse, urllib.request, urllib.error
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import pagediff
from pagediff import RAILS, RUST, RC, setup
HERE = os.path.dirname(os.path.abspath(__file__))

def put(base, path, pseudo, body):
    h = {"Host": "www.example.com", "Accept": "application/json", "X-Canvas-Test-Reset": "1",
         "X-Canvas-Test-Pseudonym": str(pseudo), "Content-Type": "application/json"}
    try:
        r = pagediff.opener.open(urllib.request.Request(base + path, data=json.dumps(body).encode(), headers=h, method="PUT"), timeout=60)
    except urllib.error.HTTPError as e:
        r = e
    served = "x-request-context-id" not in {k.lower() for k in r.headers.keys()}
    return r.status, r.read().decode(), served

def state(cid):
    code = f'''c = Course.find({cid})
a = Auditors::ActiveRecord::CourseRecord.where(course_id: c.id).order(:id).map {{ |r| d = JSON.parse(r.data); [r.event_type, r.event_source, d.slice("homeroom_course", "sync_enrollments_from_homeroom", "homeroom_course_id")] }}
j = Delayed::Job.where("handler LIKE ?", "%release_mastery_paths_content_in_course%Course {cid}\\n%").count
puts JSON.generate([c.homeroom_course, c.sync_enrollments_from_homeroom, c.homeroom_course_id, c.settings.except(:syllabus_updated_at).sort.to_h, a, j])'''
    out = subprocess.check_output(["docker", "exec", "-e", "DISABLE_SPRING=1", RC, "bin/rails", "runner", code], stderr=subprocess.DEVNULL, text=True)
    return out.strip().splitlines()[-1]

SPEC = {"allow_final_grade_override": True, "allow_student_discussion_topics": False, "allow_student_forum_attachments": True,
        "allow_student_discussion_editing": False, "allow_student_organized_groups": False, "allow_student_discussion_reporting": False,
        "allow_student_anonymous_discussion_topics": True, "course_color": "#AABBCC", "friendly_name": "drama",
        "filter_speed_grader_by_student_group": True, "hide_distribution_graphs": True, "hide_sections_on_course_users_page": True,
        "hide_final_grades": True, "lock_all_announcements": True, "usage_rights_required": True, "restrict_student_past_view": True,
        "restrict_student_future_view": True, "restrict_quantitative_data": True, "show_announcements_on_home_page": False,
        "syllabus_course_summary": False, "home_page_announcement_limit": None, "homeroom_course": True,
        "default_due_time": "9:00:00", "conditional_release": False}
CASES = [
    ("spec K-5 request", "teacher", lambda d: SPEC),
    ("homeroom link", "teacher", lambda d: {"sync_enrollments_from_homeroom": True, "homeroom_course_id": str(d["home"])}),
    ("homeroom off", "teacher", lambda d: {"homeroom_course": False, "homeroom_course_id": ""}),
    ("student refused", "student", lambda d: {"homeroom_course": True}),
]
ok = total = 0
s = setup(f"{HERE}/setup.rb")
for name, who, body_fn in CASES:
    res = {}
    for side, base in (("rails", RAILS), ("rust", RUST)):
        d = s[side]
        st, txt, served = put(base, f"/api/v1/courses/{d['course']}/settings", d[who], body_fn(d))
        n = lambda t: re.sub(rf"(?<!\d){d['home']}(?!\d)", "<home>", re.sub(rf"(?<!\d){d['course']}(?!\d)", "<course>", t))
        res[side] = (st, n(txt), n(state(d["course"])), served)
    a, b = res["rails"], res["rust"]
    good = a[:3] == b[:3] and b[3]
    total += 1; ok += good
    print(("same " if good else "DIFF ") + f"{name} status={a[0]} served={'rust' if b[3] else 'fallback'}")
    if not good:
        for i in range(3):
            if a[i] != b[i]:
                print("  rails", a[i]); print("  rust ", b[i])
print(f"{ok}/{total} identical")
sys.exit(ok != total)
