# ids-a group C: courses, assignments, submissions, modules, files, calendar,
# dashboard, pacing, enrollments, misc. Odd id forms on each route whose id
# fallback was removed. Executed by cases.py (Case, SETS, HTML, odd_forms, cases).

ER_ROWS = lambda s: "SELECT category, message, user_id, request_method FROM error_reports ORDER BY id"
ENR_ROWS = lambda s: f"SELECT id, workflow_state, updated_at FROM enrollments WHERE course_id = {s['course']} ORDER BY id"
COURSE_ROWS = lambda s: f"SELECT enrollment_term_id, workflow_state, updated_at FROM courses ORDER BY id"
PROGRESS_ROWS = lambda s: "SELECT tag, context_type, workflow_state FROM progresses ORDER BY id; SELECT tag FROM delayed_jobs ORDER BY id"
MODULE_ROWS = lambda s: "SELECT id, workflow_state, updated_at FROM context_modules ORDER BY id"
TOPIC_ROWS = lambda s: f"SELECT id, discussion_type, updated_at FROM discussion_topics WHERE context_id = {s['course']} ORDER BY id"
GC_ROWS = lambda s: "SELECT id, deleted_at FROM group_categories ORDER BY id; SELECT id, workflow_state FROM assignment_groups ORDER BY id"


def group_c(s):
    c, g, sub, root = s["course"], s["group"], s["sub"], s["root"]
    s1, t, sec = s["s1_id"], s["teacher_id"], s["sec"]
    forms = lambda n: odd_forms(n)
    T = ["teacher", "outsider", None]
    A = ["admin", "s1", None]
    out = []

    # assignments index: where(id: assignment_ids), where(assignment_group_id:)
    out += cases("asg ids", f"/api/v1/courses/{c}/assignments?assignment_ids[]={{X}}", forms(s["asg_open"]), T)
    out += cases("asg group", f"/api/v1/courses/{c}/assignment_groups/{{X}}/assignments", ["5abc", "0~5", "1~5", "abc"], ["teacher", "s1"])
    out += cases("asg group param", f"/api/v1/courses/{c}/assignments?assignment_group_id={{X}}", ["5abc", "abc", "%205"], ["teacher"])
    out += cases("ag ids", f"/api/v1/courses/{c}/assignment_groups?include[]=assignments&assignment_ids[]={{X}}", forms(s["asg_open"]), ["teacher", "s1"])

    # audit: api_find(User.active), course.all_users.find, Pseudonym find
    out += cases("audit user", "/api/v1/audit/authentication/users/{X}", forms(s1) + ["self", "sis_user_id:SL-T", f"uuid:{s['s1_uuid']}"], A)
    out += cases("audit login", "/api/v1/audit/authentication/logins/{X}", forms(s["teacher_p"]), ["admin", "s1"])
    out += cases("gc student", "/api/v1/audit/grade_change/students/{X}", forms(s1) + ["sis_user_id:SL-T"], ["admin", "s1"])
    out += cases("gc course student", f"/api/v1/audit/grade_change/courses/{c}/students/{{X}}", forms(s1), ["admin", "teacher"])
    out += cases("gc course grader", f"/api/v1/audit/grade_change/courses/{c}/graders/{{X}}", forms(t), ["admin"])
    out += cases("gc query student", f"/api/v1/audit/grade_change?course_id={c}&student_id={{X}}", forms(s1) + ["sis_user_id:SL-T"], ["admin"])

    # calendar context_codes: an id on another shard matches nothing
    out += cases("cal codes", "/api/v1/calendar_events?all_events=1&context_codes[]=course_{X}", [str(10**13 + c), f"1~{c}", f"{c}abc"], ["teacher", "s1"])

    # context pages (require_user, then require_context, then the user id)
    out += cases("a11y", "/courses/{X}/accessibility", forms(c) + ["sis_course_id:SL-C"], T, accept=HTML)
    out += cases("group roster user", f"/groups/{g}/users/{{X}}", forms(s1) + ["+5", f"0{s1}"], ["teacher", "s1", None], accept=HTML)
    out += cases("group roster grp", "/groups/{X}/users/" + str(s1), forms(g) + ["sis_group_id:SL-G"], ["teacher"], accept=HTML)
    out += cases("course usage json", f"/courses/{{X}}/users/{s1}/usage", forms(c), T)
    out += cases("course usage user json", f"/courses/{c}/users/{{X}}/usage", forms(s1), T)
    out += cases("course usage html", f"/courses/{{X}}/users/{s1}/usage", forms(c), ["teacher", None], accept=HTML)
    out += cases("course usage user html", f"/courses/{c}/users/{{X}}/usage", forms(s1), ["teacher"], accept=HTML)
    out += cases("group usage json", f"/groups/{{X}}/users/{s1}/usage", forms(g), T)
    out += cases("group usage html", f"/groups/{{X}}/users/{s1}/usage", forms(g), ["teacher", None], accept=HTML)
    out += cases("course undelete", "/courses/{X}/undelete", forms(c), T, accept=HTML)
    out += cases("group undelete", "/groups/{X}/undelete", forms(g), ["teacher", None], accept=HTML)
    for f in ["5abc", "0~5", "abc"]:
        for who in ["teacher", "s1", None]:
            out.append(Case(f"undelete item ctx {f} {who}", f"/courses/{f}/undelete/group_category_1", who, "POST", write=True, rows=GC_ROWS))
            out.append(Case(f"undelete item id {f} {who}", f"/courses/{c}/undelete/group_category_{f}", who, "POST", write=True, rows=GC_ROWS))
            out.append(Case(f"undelete item ag {f} {who}", f"/courses/{c}/undelete/assignment_group_{f}", who, "POST", write=True, rows=GC_ROWS))

    # courses#users: where(course_section_id:), where(id: user_ids), differentiation tags
    out += cases("users sections", f"/api/v1/courses/{c}/users?section_ids[]={{X}}", forms(sec), ["teacher", "s1"])
    out += cases("users ids", f"/api/v1/courses/{c}/users?user_ids[]={{X}}", forms(s1), ["teacher", "s1"])
    out += cases("users ids csv", f"/api/v1/courses/{c}/users?user_ids={s1},{{X}}", ["abc", f"{t}abc"], ["teacher"])
    out += cases("users tags", f"/api/v1/courses/{c}/users?differentiation_tag_id[]={{X}}", ["5abc", "abc"], ["teacher"])

    # roster_user: Api::ID_REGEX after the authorization
    out += cases("roster user", f"/courses/{c}/users/{{X}}", forms(s1) + ["+5", f"0{s1}"], ["teacher", "outsider", None], accept=HTML)

    # unenroll / conclude: @context.enrollments.find (404 before any write)
    for f in ["5abc", "0~5", "1~5", "abc", "%205"]:
        for who in ["teacher", "s1", None]:
            out.append(Case(f"unenroll {f} {who}", f"/courses/{c}/unenroll/{f}", who, "DELETE", write=True, rows=ENR_ROWS))
            out.append(Case(f"conclude {f} {who}", f"/courses/{c}/conclude_user/{f}", who, "DELETE", write=True, rows=ENR_ROWS))
            out.append(Case(f"limit_user {f} {who}", f"/courses/{c}/limit_user_grading/{f}", who, "POST", form={"limit": "1"}, write=True, rows=ENR_ROWS))

    # locks: where(id: ids)
    out += cases("locks", f"/courses/{c}/locks?assets=assignment_{{X}},quiz_{{X}},discussion_topic_{{X}}", forms(s["asg_open"]), ["teacher", "s1"])

    # course pages behind get_context
    for name, tail in [("offline exports", "offline_web_exports"), ("start offline", "start_offline_web_export"),
                       ("youtube", "youtube_migration"), ("exports", "content_exports"),
                       ("migrations", "content_migrations"), ("pacing page", "course_pacing")]:
        out += cases(name, "/courses/{X}/" + tail, forms(c) + ["sis_course_id:SL-C"], ["teacher", None], accept=HTML)

    # courses_for_user: api_find_all root_account_id, api_find(Account.active) account_id
    out += cases("cfu root", "/api/v1/courses?root_account_id={X}", forms(root) + ["self", "sis_account_id:SL-A"], ["teacher"])
    out += cases("cfu account", "/api/v1/courses?account_id={X}", forms(sub) + ["self", "sis_account_id:SL-A"], ["teacher", "admin"])

    # self_enrollment: get_context's api_find
    out += cases("self enrollment", "/courses/{X}/self_enrollment/" + str(s["course_long_code"]), forms(c) + ["sis_course_id:SL-C"], ["s1", None], accept=HTML)

    # course create/update term_id: api_find(enrollment_terms)
    for f in ["5abc", "0~5", "1~5", "abc", "-1"]:
        out.append(Case(f"update term {f}", f"/api/v1/courses/{c}", "admin", "PUT", form={"course[term_id]": f}, write=True, rows=COURSE_ROWS))
        out.append(Case(f"create term {f}", f"/api/v1/accounts/{root}/courses", "admin", "POST",
                        form={"course[name]": "ids-c", "course[term_id]": f}, write=True, rows=COURSE_ROWS))
    # batch_update: Api.map_ids skips 0~5, 12abc, +5
    for f in ["0~5", f"{c}abc", "+5", "-1", str(10**13 + c)]:
        out.append(Case(f"batch update {f}", f"/api/v1/accounts/{root}/courses", "admin", "PUT",
                        form={"event": "offer", "course_ids[]": f}, write=True, rows=PROGRESS_ROWS))

    # todo: api_find_all(Course, course_ids)
    out += cases("todo course_ids", "/api/v1/users/self/todo?course_ids[]={X}", forms(c) + ["sis_course_id:SL-C", f"uuid:{s['course_uuid']}"], ["teacher", "s1"])

    # update_discussion_types: where(id: threaded)
    for f in ["5abc", "abc", "0~5"]:
        out.append(Case(f"discussion types {f}", f"/api/v1/courses/{c}/discussion_topics/update_discussion_types", "teacher", "PUT",
                        json_body={"threaded": [f], "not_threaded": []}, write=True, rows=TOPIC_ROWS))

    # sections
    out += cases("user_count exclude", f"/courses/{c}/sections/user_count?exclude[]=section_{{X}}", forms(sec), ["teacher"])
    out += cases("section show course", "/courses/{X}/sections/" + str(sec), forms(c), ["teacher", None], accept=HTML)
    out += cases("section show", f"/courses/{c}/sections/{{X}}", forms(sec) + ["sis_section_id:x"], ["teacher", "outsider"], accept=HTML)

    # account pages through page::account_id_param
    out += cases("terms page", "/accounts/{X}/terms", forms(root) + ["self", "sis_account_id:SL-A"], ["admin", "teacher"], accept=HTML)
    out += cases("account outcomes", "/accounts/{X}/outcomes", forms(sub) + ["self", "sis_account_id:SL-A"], ["admin"], accept=HTML)

    # feature flags: api_find of the context
    out += cases("ff course", "/api/v1/courses/{X}/features", forms(c) + ["sis_course_id:SL-C"], ["teacher", "outsider", None])
    out += cases("ff account", "/api/v1/accounts/{X}/features", forms(sub) + ["sis_account_id:SL-A"], ["admin", "teacher"])
    out += cases("ff user", "/api/v1/users/{X}/features", forms(s1) + ["self", "sis_user_id:SL-T"], ["admin", "s1"])

    # rce_config: get_context
    out += cases("rce_config", "/api/v1/services/rce_config?course_id={X}", forms(c) + ["sis_course_id:SL-C"], ["teacher", "outsider"])

    # modules batch update: Api.map_non_sis_ids
    for f in ["0~5", "1~5", "5abc"]:
        out.append(Case(f"modules batch {f}", f"/api/v1/courses/{c}/modules", "teacher", "PUT",
                        form={"event": "publish", "module_ids[]": f}, write=True, rows=MODULE_ROWS))

    # choose_mastery_path: get_context, then context_module_tags.find
    out += cases("choose course", "/courses/{X}/modules/items/1/choose", forms(c), ["s1", None], accept=HTML)
    out += cases("choose item", f"/courses/{c}/modules/items/{{X}}/choose", forms(1), ["s1"], accept=HTML)

    # course pacing API: api_find course, find pace / enrollment / section
    out += cases("pacing new", "/api/v1/courses/{X}/course_pacing/new", forms(c), ["teacher", "s1"])
    out += cases("pacing show", f"/api/v1/courses/{c}/course_pacing/{{X}}", forms(1), ["teacher"])
    out += cases("pacing enrollment", f"/api/v1/courses/{c}/course_pacing/new?enrollment_id={{X}}", forms(1), ["teacher"])
    out += cases("pacing section", f"/api/v1/courses/{c}/course_pacing/new?course_section_id={{X}}", forms(sec), ["teacher"])
    out += cases("blackout show", f"/api/v1/courses/{c}/blackout_dates/{{X}}", forms(1), ["teacher"])

    # students/submissions: Api.map_ids skips 0~5, 12abc
    out += cases("student_ids", f"/api/v1/courses/{c}/students/submissions?student_ids[]={{X}}", forms(s1) + ["sis_user_id:SL-T"], ["teacher", "s1"])

    # files: parent_folder_id find_by (404 before the attachment write)
    for f in ["5abc", "0~5", "1~5", "abc"]:
        out.append(Case(f"upload folder {f}", f"/api/v1/courses/{c}/files", "teacher", "POST",
                        form={"name": "x.txt", "size": "3", "parent_folder_id": f}, write=True,
                        rows=lambda s: "SELECT id, display_name FROM attachments ORDER BY id"))
    return out


SETS["C"] = group_c
