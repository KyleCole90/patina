"""Batch 2: gradebook bulk writes + wiki pages non-AI + AI alt text:
- PUT /api/v1/courses/:course_id/update_final_grade_overrides
- PUT /api/v1/courses/:course_id/apply_score_to_ungraded_submissions
- POST /api/v1/courses/:course_id/pages/:url_or_id/accessibility/queue_scan
- POST /api/v1/courses/:course_id/pages_ai/alt_text
- POST /api/v1/groups/:group_id/pages_ai/alt_text
- GET /courses/:course_id/new_page
- GET /groups/:group_id/new_page
- GET /groups/:group_id/pages/:wiki_page_id/revisions
- GET /groups/:group_id/wiki
"""

DB_QUERIES = [
    "SELECT string_agg(concat_ws('|', id, context_id, context_type, user_id, tag, workflow_state), ',' ORDER BY id) FROM progresses",
    "SELECT string_agg(concat_ws('|', priority, tag, strand, singleton, handler), '\n---\n' ORDER BY id) FROM delayed_jobs WHERE tag IN ('Gradebook::FinalGradeOverrides.process_bulk_update', 'Gradebook::ApplyScoreToUngradedSubmissions.process_apply_score', 'Accessibility::ResourceScannerService#scan_resource')",
    "SELECT string_agg(concat_ws('|', id, course_id, wiki_page_id, resource_name, resource_workflow_state, workflow_state, error_message, issue_count), ',' ORDER BY id) FROM accessibility_resource_scans",
    "SELECT count(*) FROM error_reports",
]

def cases(s):
    c1, c2 = s["c1"], s["c2"]
    g1, g1_fp, g2 = s["g1"], s["g1_fp"], s["g2"]
    p1, gp, asg, stu = s["p1_url"], s["gp_url"], s["asg"], s["student_id"]
    out = []

    # 1. update_final_grade_overrides
    for who in [None, "student", "outsider", "teacher"]:
        out.append((who, "PUT", f"/api/v1/courses/{c1}/update_final_grade_overrides", {"override_scores": [{"student_id": stu, "override_score": 95}]}))
    # Disabled on c2, bad grading_period_id on c1
    out += [
        ("outsider", "PUT", f"/api/v1/courses/{c2}/update_final_grade_overrides", {"override_scores": [{"student_id": stu, "override_score": 95}]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/update_final_grade_overrides", {"grading_period_id": 9999, "override_scores": [{"student_id": stu, "override_score": 95}]}),
    ]

    # 2. apply_score_to_ungraded_submissions
    for who in [None, "student", "outsider", "teacher"]:
        out.append((who, "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {
            "percent": "50.0", "mark_as_missing": True, "only_past_due": False,
            "assignment_ids": [str(asg)], "student_ids": [str(stu)],
        }))
    # Validation errors + excused + disabled on c2
    out += [
        ("outsider", "PUT", f"/api/v1/courses/{c2}/apply_score_to_ungraded_submissions", {"percent": "50", "assignment_ids": [str(s["asg2"])], "student_ids": [str(stu)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"assignment_ids": [str(asg)], "student_ids": [str(stu)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"percent": "50", "excused": True, "assignment_ids": [str(asg)], "student_ids": [str(stu)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"percent": "150", "assignment_ids": [str(asg)], "student_ids": [str(stu)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"excused": True, "assignment_ids": [str(asg)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"excused": True, "student_ids": [str(stu)]}),
        ("teacher", "PUT", f"/api/v1/courses/{c1}/apply_score_to_ungraded_submissions", {"excused": True, "assignment_ids": [str(asg)], "student_ids": [str(stu)]}),
    ]

    # 3. accessibility_queue_scan (twice to test already-queued idempotency + missing page + disabled)
    for who in [None, "student", "outsider", "teacher"]:
        out.append((who, "POST", f"/api/v1/courses/{c1}/pages/{p1}/accessibility/queue_scan", {}))
    out += [
        ("teacher", "POST", f"/api/v1/courses/{c1}/pages/{p1}/accessibility/queue_scan", {}),
        ("teacher", "POST", f"/api/v1/courses/{c1}/pages/no-such-page/accessibility/queue_scan", {}),
    ]

    # 4. ai_generate_alt_text (course + group, enabled -> AI client unavailable; disabled -> feature unavailable)
    for who in [None, "student", "outsider", "teacher"]:
        out.append((who, "POST", f"/api/v1/courses/{c1}/pages_ai/alt_text", {}))
        out.append((who, "POST", f"/api/v1/groups/{g1}/pages_ai/alt_text", {}))
    out += [
        ("outsider", "POST", f"/api/v1/courses/{c2}/pages_ai/alt_text", {}),
        ("outsider", "POST", f"/api/v1/groups/{g2}/pages_ai/alt_text", {}),
    ]

    # 5. wiki_pages#new (course + group, enabled on c1/g1, disabled on c2/g2)
    for who in [None, "teacher", "student_session", "outsider_session", "teacher_session"]:
        out.append((who, "GET", f"/courses/{c1}/new_page", None))
        out.append((who, "GET", f"/groups/{g1}/new_page", None))
    out += [
        ("outsider_session", "GET", f"/courses/{c2}/new_page", None),
        ("student_session", "GET", f"/groups/{g2}/new_page", None),
    ]

    # 6. group wiki front_page (g1 no front page -> redirect; g1_fp has front page -> 200 HTML)
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out.append((who, "GET", f"/groups/{g1}/wiki", None))
        out.append((who, "GET", f"/groups/{g1_fp}/wiki", None))

    # 7. group wiki revisions
    for who in [None, "teacher", "outsider_session", "student_session", "teacher_session"]:
        out.append((who, "GET", f"/groups/{g1}/pages/{gp}/revisions", None))

    return out
