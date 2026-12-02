"""Batch 3: assignment_groups web CRUD, anonymous_submissions writes,
submissions#audit_events, and /courses/:id/submissions + /accounts/:id/submissions aliases.
"""

DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, name, group_weight, workflow_state, position), ',' ORDER BY id) FROM assignment_groups",
    "SELECT string_agg(concat_ws('|', id, redo_request, workflow_state), ',' ORDER BY id) FROM submissions",
    "SELECT string_agg(concat_ws('|', id, submission_id, author_id, comment), ',' ORDER BY id) FROM submission_comments",
    "SELECT count(*) FROM error_reports",
]

JSON_HDR = {"Accept": "application/json"}
XHR_JSON = {"Accept": "application/json", "X-Requested-With": "XMLHttpRequest"}

def cases(s):
    c1, root = s["c1"], s["root_id"]
    ag, asg, sub_id = s["ag"], s["asg"], s["asg_sub"]
    stu, anon = s["student_id"], s["asg_sub_anon"]
    out = []

    # 1. assignment_groups show/update/destroy (HTML + JSON)
    for who in [None, "teacher", "student_session", "outsider_session", "teacher_session"]:
        out += [
            (who, "GET", f"/courses/{c1}/assignment_groups/{ag}", None),
            (who, "GET", f"/courses/{c1}/assignment_groups/{ag}", None, JSON_HDR),
            (who, "PUT", f"/courses/{c1}/assignment_groups/{ag}", [("assignment_group[name]", f"AG PUT {who}")], JSON_HDR),
            (who, "PATCH", f"/courses/{c1}/assignment_groups/{ag}", [("assignment_group[name]", f"AG PATCH {who}")], JSON_HDR),
        ]
    out += [
        ("teacher_session", "PUT", f"/courses/{c1}/assignment_groups/{ag}", [("assignment_group[name]", "AG HTML PUT")]),
        ("teacher_session", "PATCH", f"/courses/{c1}/assignment_groups/{ag}", [("assignment_group[name]", "AG HTML PATCH")]),
        ("teacher_session", "GET", f"/courses/{c1}/assignment_groups/999999", None, JSON_HDR),
    ]
    # Destroy a spare group (ag_del) — unauthorized first, then teacher JSON, then show deleted group
    ag_del = s["ag_del"]
    for who in [None, "teacher", "student_session", "outsider_session"]:
        out.append((who, "DELETE", f"/courses/{c1}/assignment_groups/{ag_del}", None, JSON_HDR))
    out += [
        ("teacher_session", "DELETE", f"/courses/{c1}/assignment_groups/{ag_del}", None, JSON_HDR),
        ("teacher_session", "GET", f"/courses/{c1}/assignment_groups/{ag_del}", None),
    ]
    # Destroy second spare group via HTML
    out.append(("teacher_session", "DELETE", f"/courses/{c1}/assignment_groups/{s['ag_del2']}", None))

    # 2. anonymous_submissions#update and #redo_submission
    for who in [None, "teacher", "student_session", "outsider_session", "teacher_session"]:
        out += [
            (who, "PUT", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}", [("submission[comment]", f"Anon cmt {who}")], XHR_JSON),
            (who, "PUT", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/reassign", [], XHR_JSON),
        ]

    # 3. submissions#audit_events
    for who in [None, "admin", "student_session", "teacher_session", "outsider_session", "admin_session"]:
        out.append((who, "GET", f"/courses/{c1}/assignments/{asg}/submissions/{sub_id}/audit_events", None, JSON_HDR))
    out.append(("admin_session", "GET", f"/courses/{c1}/assignments/{asg}/submissions/{sub_id}/audit_events", None))

    # 4. /courses/:course_id/submissions (index, create, show, update PUT/PATCH)
    for who in [None, "teacher", "student_session", "outsider_session", "teacher_session"]:
        out += [
            (who, "GET", f"/courses/{c1}/submissions?assignment_id={asg}", None),
            (who, "GET", f"/courses/{c1}/submissions/{stu}?assignment_id={asg}", None, JSON_HDR),
            (who, "PUT", f"/courses/{c1}/submissions/{stu}", [("assignment_id", str(asg)), ("submission[comment]", f"CSub PUT {who}")], XHR_JSON),
            (who, "PATCH", f"/courses/{c1}/submissions/{stu}", [("assignment_id", str(asg)), ("submission[comment]", f"CSub PATCH {who}")], XHR_JSON),
        ]
    out += [
        ("teacher_session", "GET", f"/courses/{c1}/submissions", None),
        ("teacher_session", "GET", f"/courses/{c1}/submissions/{stu}", None),
        ("teacher_session", "PUT", f"/courses/{c1}/submissions/{stu}", [("submission[comment]", "No asg")], XHR_JSON),
        ("student_session", "POST", f"/courses/{c1}/submissions", [("assignment_id", str(asg)), ("submission[submission_type]", "online_text_entry"), ("submission[body]", "<p>via course subs</p>")]),
        ("outsider_session", "POST", f"/courses/{c1}/submissions", [("assignment_id", str(asg)), ("submission[submission_type]", "online_text_entry"), ("submission[body]", "<p>nope</p>")]),
        (None, "POST", f"/courses/{c1}/submissions", [("assignment_id", str(asg)), ("submission[submission_type]", "online_text_entry"), ("submission[body]", "<p>anon</p>")]),
    ]

    # 5. /accounts/:account_id/submissions (index, create, show, update PUT/PATCH)
    for who in [None, "student_session", "admin_session"]:
        out += [
            (who, "GET", f"/accounts/{root}/submissions", None),
            (who, "POST", f"/accounts/{root}/submissions", []),
            (who, "GET", f"/accounts/{root}/submissions/{stu}", None),
            (who, "PUT", f"/accounts/{root}/submissions/{stu}", []),
            (who, "PATCH", f"/accounts/{root}/submissions/{stu}", []),
        ]

    return out
