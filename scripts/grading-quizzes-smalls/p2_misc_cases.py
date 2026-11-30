H = "text/html"
def cases(s):
    c, sis = s["c"], s["sis"]
    hexsis = sis.encode().hex()
    out = []
    for who in ("admin", "t"):
        for ref in (f"sis_course_id:{sis}", f"hex:sis_course_id:{hexsis}", f"sis_integration_id:{s['int']}", f"uuid:{s['c_uuid']}",
                    "sis_course_id:NOPE", "sis_foo:bar", "-1", "abc", f"%20{c}"):
            out.append((who, "GET", f"/api/v1/courses/{ref}.json"))
        out.append((who, "GET", f"/api/v1/courses/sis_course_id:{sis}/users.json?enrollment_type=student"))
        out.append((who, "GET", f"/api/v1/courses/sis_course_id:{sis}/students.json"))
        out.append((who, "GET", "/api/v1/courses/-1/outcome_rollups"))
        out.append((who, "GET", f"/api/v1/courses/sis_course_id:{sis}/outcome_rollups"))
    out.append(("o", "GET", f"/api/v1/users/{s['o_id']}/missing_submissions?observed_user_id={s['s_id']}&course_ids[]="))
    out.append(("o", "GET", f"/api/v1/users/{s['o_id']}/missing_submissions?observed_user_id={s['s_id']}&course_ids[]=&course_ids[]={c}"))
    # course locale "is": JSON without translated text
    for who in ("t", "s"):
        out.append((who, "GET", f"/api/v1/courses/{s['is']}/sections"))
        out.append((who, "GET", f"/api/v1/courses/{s['is']}/module_item_sequence?asset_type=ModuleItem&asset_id={s['tag']}"))
        out.append((who, "GET", f"/api/v1/courses/{s['is']}/assignments/{s['a']}/date_details"))
    # masquerading: enrollments
    out.append(("admin", "GET", f"/api/v1/courses/{c}/enrollments?as_user_id={s['s_id']}"))
    out.append(("admin", "GET", f"/api/v1/courses/{c}/enrollments?as_user_id={s['o_id']}&per_page=1"))
    # routing 404s
    out.append(("t", "POST", f"/api/lti/assignments/{s['a']}/files/1/originality_report"))
    out.append(("t", "POST", f"/api/lti/assignments/{s['a']}/files/1/originality_report", H))
    out.append(("t", "GET", f"/api/lti/assignments/{s['a']}/submissions/1999originality_report/43"))
    out.append(("t", "GET", f"/courses/{c}/quizzes/5/fonts/KaTeX_Main-Regular.woff2", "*/*"))
    out.append(("t", "GET", f"/courses/{c}/pages/math/fonts/KaTeX_Main-Regular.woff2", "*/*"))
    out.append((None, "GET", f"/courses/{c}/pages/math/fonts/KaTeX_Main-Regular.woff2", "*/*"))
    return out
