"""Batch 6: external-service & remaining routes:
- GET  /submissions/:submission_id/comments (submission_comments#index PDF)
- GET  /courses/:course_id/assignments/:assignment_id/{banks,build,course_concluded,errors,exports,launch,moderation,observing,reporting,settings,taking,version} (new_quizzes#launch)
- GET  /courses/:course_id/banks(/*path) & /accounts/:account_id/banks(/*path) (new_quizzes#banks)
- GET  /courses/:course_id/assignments/:assignment_id/submissions/:submission_id/{originality_report,turnitin,vericite}/:asset_string
- POST /courses/:course_id/assignments/:assignment_id/submissions/:submission_id/vericite/resubmit
- GET  /courses/:course_id/assignments/:assignment_id/anonymous_submissions/:anonymous_id/{originality_report,turnitin,vericite}/:asset_string
- POST /courses/:course_id/assignments/:assignment_id/anonymous_submissions/:anonymous_id/{turnitin,vericite}/resubmit
"""

DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, turnitin_data), ',' ORDER BY id) FROM submissions",
    "SELECT count(*) FROM delayed_jobs",
    "SELECT count(*) FROM error_reports",
]

JSON_HDR = {"Accept": "application/json"}

def cases(s):
    c1, root = s["c1"], s["root_id"]
    asg, sub_id = s["asg"], s["asg_sub"]
    stu, anon = s["student_id"], s["asg_sub_anon"]
    asset = f"submission_{sub_id}"
    out = []

    # 1. submission_comments#index (PDF)
    for who in [None, "teacher", "student_session", "outsider_session", "teacher_session"]:
        out.append((who, "GET", f"/submissions/{sub_id}/comments", None))

    # 2. new_quizzes#launch & #banks (flag disabled -> unauthorized; enabled without quiz_lti -> unauthorized)
    nq_paths = [
        f"/courses/{c1}/assignments/{asg}/banks",
        f"/courses/{c1}/assignments/{asg}/build",
        f"/courses/{c1}/assignments/{asg}/course_concluded",
        f"/courses/{c1}/assignments/{asg}/errors",
        f"/courses/{c1}/assignments/{asg}/exports",
        f"/courses/{c1}/assignments/{asg}/launch",
        f"/courses/{c1}/assignments/{asg}/moderation",
        f"/courses/{c1}/assignments/{asg}/observing",
        f"/courses/{c1}/assignments/{asg}/reporting",
        f"/courses/{c1}/assignments/{asg}/settings",
        f"/courses/{c1}/assignments/{asg}/taking",
        f"/courses/{c1}/assignments/{asg}/version",
        f"/courses/{c1}/banks",
        f"/accounts/{root}/banks",
    ]
    for path in nq_paths:
        for who in [None, "student_session", "teacher_session"]:
            out.append((who, "GET", path, None))

    # 3. Plagiarism report & resubmit routes (submissions + anonymous_submissions)
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out += [
            (who, "GET", f"/courses/{c1}/assignments/{asg}/submissions/{stu}/originality_report/{asset}", None),
            (who, "GET", f"/courses/{c1}/assignments/{asg}/submissions/{stu}/turnitin/{asset}", None),
            (who, "GET", f"/courses/{c1}/assignments/{asg}/submissions/{stu}/vericite/{asset}", None),
            (who, "POST", f"/courses/{c1}/assignments/{asg}/submissions/{stu}/vericite/resubmit", []),
            (who, "GET", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/originality_report/{asset}", None),
            (who, "GET", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/turnitin/{asset}", None),
            (who, "GET", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/vericite/{asset}", None),
            (who, "POST", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/turnitin/resubmit", []),
            (who, "POST", f"/courses/{c1}/assignments/{asg}/anonymous_submissions/{anon}/vericite/resubmit", []),
        ]

    return out
