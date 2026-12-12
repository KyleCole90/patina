"""Read module documents with a conditional release rule and a checkpointed topic."""
CASES = []
for role in ("teacher", "student", "observer", "outsider", "logged-out"):
    for doc, file in (("DOC_GET_MODULE_ITEMS", "ops_modules.rs"), ("DOC_GET_MODULE_ITEMS_STUDENT", "ops_batch2.rs")):
        CASES.append((doc + "-" + role, file, doc, {"moduleId": str(S["paths"])}, S.get(role + "_pid"), "w"))

for role in ("student", "teacher", "outsider", "logged-out"):
    dates = {"startDate": "2025-01-01T00:00:00Z", "endDate": "2028-01-01T00:00:00Z"}
    for op in ("COURSE_WORK", "COURSE_STATISTICS"):
        args = dict(dates, userId=str(S["student_id"]))
        CASES.append((op + "-" + role, "ops_dashboard.rs", "DOC_USER_" + op + "_PLAIN",
                      args, S.get(role + "_pid"), "w"))

for role in ("teacher", "student", "outsider", "logged-out"):
    CASES.append(("notifications-" + role, "ops_dashboard.rs", "DOC_DASHBOARD_NOTIFICATIONS_PLAIN",
                  {}, S.get(role + "_pid"), "w"))
    CASES.append(("menu-" + role, "ops_dashboard.rs", "DOC_USER_COURSES_PLAIN",
                  {"userID": str(S["student_id"])}, S.get(role + "_pid"), "w"))
    CASES.append(("widget-" + role, "ops_dashboard.rs", "DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_PLAIN",
                  {"widgetId": "announcements-widget", "filters": {"filter": "read"}}, S.get(role + "_pid"), "w"))

for index, config in enumerate(("[]", "true", "false", "2", "text", "{filters: true}",
                                "{filters: false}", "{filters: []}", "{filters: text}", "{filters: 1}")):
    sql = f"UPDATE users SET preferences=E'---\\n:widget_dashboard_config: {config}\\n' WHERE id={S['student_id']}"
    for args in ({"filters": {"filter": "read"}}, {}):
        CASES.append((f"widget-{index}-{'set' if args else 'get'}", "ops_dashboard.rs",
                      "DOC_UPDATE_WIDGET_DASHBOARD_CONFIG_PLAIN", dict(args, widgetId="announcements-widget"),
                      S["student_pid"], "w", sql))

sub = S["checkpoint_submission"]
for op in ("SUBMISSIONS", "STUDENT"):
    doc = "DOC_GRADEBOOK_" + op
    variables = dict(courseId=str(S["modules_course"]))
    if op == "STUDENT":
        variables["userId"] = str(S["student_id"])
    for role in ("teacher", "student", "outsider", "logged-out"):
        CASES.append((op + "-" + role, "ops_grading.rs", doc, variables, S.get(role + "_pid"), "w"))
    for name, sql in (
        ("inactive", f"UPDATE submissions SET workflow_state='deleted' WHERE id={sub}"),
        ("missing", f"DELETE FROM submissions WHERE id={sub}"),
        ("deduction", f"UPDATE submissions SET score=2,grade='2',points_deducted=1.25 WHERE id={sub}"),
        ("anonymous", f"""UPDATE assignments SET anonymous_grading=true,
          settings='{{"new_quizzes":{{"anonymous_participants":true}}}}' WHERE id={S['parent']}"""),
    ):
        CASES.append((op + "-" + name, "ops_grading.rs", doc, variables, S["teacher_pid"], "w", sql))
