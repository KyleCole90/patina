"""Gate 1 flows for wave 24 users-accounts."""

J = "application/json"


def enr(s):
    c = s["c"]
    F = []
    def api(method, path, who="admin", form=None):
        return lambda d: d.req(method, path, who=who, form=form, accept=J)
    F.append(("delete student with observer, scores, group, appointment", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e1']}?task=delete")))
    F.append(("conclude student with favorites and scores", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e2']}?task=conclude")))
    F.append(("deactivate student with override", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e3']}?task=deactivate")))
    F.append(("delete student with shared override", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e3']}?task=delete")))
    F.append(("delete then delete again", lambda d: (d.req("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e2']}?task=delete", who="admin", accept=J),
                                                     d.req("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e2']}?task=delete", who="admin", accept=J))))
    F.append(("reactivate student with observer and favorites", api("PUT", f"/api/v1/courses/{c}/enrollments/{s['e4']}/reactivate")))
    F.append(("deactivate then reactivate", lambda d: (d.req("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e1']}?task=deactivate", who="admin", accept=J),
                                                       d.req("PUT", f"/api/v1/courses/{c}/enrollments/{s['e1']}/reactivate", who="admin", accept=J))))
    F.append(("reject invitation", api("POST", f"/api/v1/courses/{c}/enrollments/{s['inv']}/reject", who="new")))
    F.append(("enroll second section copies scores", api("POST", f"/api/v1/courses/{c}/enrollments", form={
        "enrollment[user_id]": s["s2"], "enrollment[type]": "StudentEnrollment", "enrollment[enrollment_state]": "active",
        "enrollment[course_section_id]": s["sec2"]})))
    F.append(("enroll observed student in second section", api("POST", f"/api/v1/courses/{c}/enrollments", form={
        "enrollment[user_id]": s["s1"], "enrollment[type]": "StudentEnrollment", "enrollment[enrollment_state]": "active",
        "enrollment[course_section_id]": s["sec2"]})))
    F.append(("enroll invited observed student", api("POST", f"/api/v1/courses/{c}/enrollments", form={
        "enrollment[user_id]": s["ed"], "enrollment[type]": "StudentEnrollment"})))
    F.append(("self enroll with observer and favorites", api("POST", f"/api/v1/courses/{c}/enrollments", who="ed", form={
        "enrollment[user_id]": "self", "enrollment[self_enrollment_code]": s["code"]})))
    F.append(("delete unauthorized", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e1']}?task=delete", who="s2")))
    F.append(("delete logged out", api("DELETE", f"/api/v1/courses/{c}/enrollments/{s['e1']}?task=delete", who=None)))
    F.append(("reactivate unauthorized", api("PUT", f"/api/v1/courses/{c}/enrollments/{s['e4']}/reactivate", who="s2")))
    return F


def dates(s):
    F = []
    def api(method, path, who="admin", form=None):
        return lambda d: d.req(method, path, who=who, form=form, accept=J)
    F.append(("section start change republishes pace", api("PUT", f"/api/v1/sections/{s['sec2']}", form={"course_section[start_at]": "2026-11-01T00:00:00Z"})))
    F.append(("section end change only", api("PUT", f"/api/v1/sections/{s['sec2']}", form={"course_section[end_at]": "2026-12-25T00:00:00Z"})))
    F.append(("section end in past expires temporary", api("PUT", f"/api/v1/sections/{s['sec2']}", form={"course_section[end_at]": "2026-11-20T00:00:00Z"})))
    F.append(("term date change republishes paces", api("PUT", f"/api/v1/accounts/{s['root']}/terms/{s['term2']}", form={"enrollment_term[start_at]": "2026-10-01T00:00:00Z"})))
    F.append(("term with temporary enrollment proxies", api("PUT", f"/api/v1/accounts/{s['root']}/terms/{s['term']}", form={"enrollment_term[start_at]": "2026-10-01T00:00:00Z"})))
    F.append(("term name only", api("PUT", f"/api/v1/accounts/{s['root']}/terms/{s['term']}", form={"enrollment_term[name]": "T2"})))
    F.append(("enrollments index expires temporary", api("GET", f"/api/v1/courses/{s['c']}/enrollments")))
    F.append(("crosslist into course with assignments", api("POST", f"/api/v1/sections/{s['sec2']}/crosslist/{s['target']}")))
    F.append(("section update unauthorized", api("PUT", f"/api/v1/sections/{s['sec2']}", who="s1", form={"course_section[start_at]": "2026-11-01T00:00:00Z"})))
    return F


SETS = {"enr": enr, "dates": dates}
