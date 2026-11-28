#!/usr/bin/env python3
"""Gate 1 for POST /courses/:id/gradebook/update_submission."""
import difflib, json, sys, urllib.error, urllib.parse, urllib.request

rails, rust, s = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))


def post(base, path, who, data, accept="application/json"):
    h = {
        "Host": "www.example.com",
        "X-Canvas-Test-Reset": "1",
        "X-Canvas-Test-Domain-Root-Account": str(s["root_id"]),
        "Accept": accept,
        "Content-Type": "application/x-www-form-urlencoded",
    }
    if who:
        h["X-Canvas-Test-Pseudonym"] = str(s[who + "_p"])
    body = urllib.parse.urlencode(data).encode()
    req = urllib.request.Request(base + path, data=body, headers=h, method="POST")
    try:
        r = urllib.request.urlopen(req)
    except urllib.error.HTTPError as e:
        r = e
    return r.status, r.headers.get("Location"), r.read()


VOLATILE_KEYS = {
    "created_at", "updated_at", "graded_at", "posted_at",
    "id", "lti_id", "cached_due_date", "submitted_at", "user_id",
}


def norm_val(v):
    if isinstance(v, list):
        return [norm_val(x) for x in v]
    if isinstance(v, dict):
        out = {}
        for k, val in v.items():
            if k in VOLATILE_KEYS and val is not None:
                out[k] = "VOLATILE"
            elif k == "sub_assignment_submissions" and isinstance(val, list):
                # Rails reads `assignment.sub_assignments` with no ORDER BY
                out[k] = sorted(norm_val(val), key=lambda x: str(x.get("sub_assignment_tag")))
            else:
                out[k] = norm_val(val)
        return out
    return v


def norm(raw):
    text = raw.decode("utf-8", errors="replace").strip()
    if not text:
        return ""
    try:
        return norm_val(json.loads(text))
    except Exception:
        return text


cid = s["course_id"]
path = f"/courses/{cid}/gradebook/update_submission"

# Each case supplies (name, who, path, rails_data, rust_data) using twin students
# so both servers mutate identical starting DB state.
cases = [
    (
        "checkpoint_reply_to_topic",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "4"), ("sub_assignment_tag", "reply_to_topic")],
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "4"), ("sub_assignment_tag", "reply_to_topic")],
    ),
    (
        "checkpoint_reply_to_entry_default",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "3"), ("submission[set_by_default_grade]", "true"), ("sub_assignment_tag", "reply_to_entry"), ("dont_overwrite_grades", "true")],
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "3"), ("submission[set_by_default_grade]", "true"), ("sub_assignment_tag", "reply_to_entry"), ("dont_overwrite_grades", "true")],
    ),
    (
        "checkpoint_no_tag",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "2")],
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "2")],
    ),
    (
        "checkpoint_student_refused",
        "s1",
        path,
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "2"), ("sub_assignment_tag", "reply_to_topic")],
        [("submission[assignment_id]", s["asg_cp_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "2"), ("sub_assignment_tag", "reply_to_topic")],
    ),
    (
        "default_grade_missing",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_past_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "7"), ("submission[set_by_default_grade]", "true")],
        [("submission[assignment_id]", s["asg_past_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "7"), ("submission[set_by_default_grade]", "true")],
    ),
    (
        "default_grade_not_missing",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pct_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "70"), ("submission[set_by_default_grade]", "true")],
        [("submission[assignment_id]", s["asg_pct_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "70"), ("submission[set_by_default_grade]", "true")],
    ),
    (
        "points_single",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "15")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "15")],
    ),
    (
        "points_regrade_with_version",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "18.5")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "18.5")],
    ),
    (
        "dont_overwrite_grades",
        "teacher",
        path,
        [("dont_overwrite_grades", "true"), ("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "5")],
        [("dont_overwrite_grades", "true"), ("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "5")],
    ),
    (
        "by_anonymous_id",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[anonymous_id]", s["s1_rails_anon"]), ("submission[grade]", "19")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[anonymous_id]", s["s1_rust_anon"]), ("submission[grade]", "19")],
    ),
    (
        "percent_no_sign",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pct_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "85")],
        [("submission[assignment_id]", s["asg_pct_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "85")],
    ),
    (
        "excuse_true",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pf_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[excuse]", "true")],
        [("submission[assignment_id]", s["asg_pf_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[excuse]", "true")],
    ),
    (
        "excuse_false_and_grade_batch",
        "teacher",
        path,
        [
            ("submissions[0][assignment_id]", s["asg_pf_id"]),
            ("submissions[0][user_id]", s["s1_rails_id"]),
            ("submissions[0][excuse]", "false"),
            ("submissions[1][assignment_id]", s["asg_pts_id"]),
            ("submissions[1][user_id]", s["s2_rails_id"]),
            ("submissions[1][grade]", "12"),
        ],
        [
            ("submissions[0][assignment_id]", s["asg_pf_id"]),
            ("submissions[0][user_id]", s["s1_rust_id"]),
            ("submissions[0][excuse]", "false"),
            ("submissions[1][assignment_id]", s["asg_pts_id"]),
            ("submissions[1][user_id]", s["s2_rust_id"]),
            ("submissions[1][grade]", "12"),
        ],
    ),
    (
        "grade_and_excuse_error",
        "teacher",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "10"), ("submission[excuse]", "true")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "10"), ("submission[excuse]", "true")],
    ),
    (
        "limited_ta_other_section_filtered",
        "limited_ta",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s2_rails_id"]), ("submission[grade]", "5")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s2_rust_id"]), ("submission[grade]", "5")],
    ),
    (
        "student_refused",
        "s1",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "20")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "20")],
    ),
    (
        "outsider_refused",
        "outsider",
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "20")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "20")],
    ),
    (
        "anon_refused",
        None,
        path,
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rails_id"]), ("submission[grade]", "20")],
        [("submission[assignment_id]", s["asg_pts_id"]), ("submission[user_id]", s["s1_rust_id"]), ("submission[grade]", "20")],
    ),
]

same = 0
for name, who, p, ra, ru in cases:
    a = post(rails, p, who, ra)
    b = post(rust, p, who, ru)
    probs = []
    if a[0] != b[0]:
        probs.append(f"status {a[0]} vs {b[0]}")
    if a[1] != b[1]:
        probs.append(f"location {a[1]!r} vs {b[1]!r}")
    na, nb = norm(a[2]), norm(b[2])
    if na != nb:
        diff = list(
            difflib.unified_diff(
                json.dumps(na, indent=2, sort_keys=True).splitlines(),
                json.dumps(nb, indent=2, sort_keys=True).splitlines(),
                fromfile="rails",
                tofile="rust",
                lineterm="",
                n=2,
            )
        )
        probs.append("body diff:\n" + "\n".join(diff[:40]))
    if probs:
        print(f"DIFF {name} ({who} {p})\n  " + "\n  ".join(probs))
    else:
        same += 1

print(f"{same} of {len(cases)} identical")
sys.exit(0 if same == len(cases) else 1)
