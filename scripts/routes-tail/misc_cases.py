def cases(s):
    out = []
    for who in ("admin", "t"):
        out.append((who, "GET", f"/api/v1/accounts/{s['root']}/admins?include=uuid"))
        out.append((who, "GET", f"/api/v1/accounts/{s['root']}/admins?include[]=uuid"))
    inc = "include[]=enrollments&include[]=current_grading_period_scores"
    for who in ("t", "s", "admin"):
        for c in (s["c"], s["c2"]):
            out.append((who, "GET", f"/api/v1/courses/{c}/users?{inc}"))
            out.append((who, "GET", f"/api/v1/courses/{c}/users/{s['s_id']}?{inc}"))
            out.append((who, "GET", f"/api/v1/courses/{c}/users/{s['s_id']}?include[]=enrollments&include[]=current_grading_period_scores&include[]=current_points"))
    out.append(("t", "GET", f"/api/v1/courses/{s['c']}/users?include[]=enrollments&student_id"))
    for who in ("t", "s"):
        out.append((who, "GET", f"/api/v1/progress/{s['pr']}"))
        out.append((who, "GET", f"/api/v1/progress/{s['pr2']}"))
    q = "include[]=total_scores&include[]=current_grading_period_scores&include[]=restrict_quantitative_data"
    for who in ("s", "t", "admin"):
        out.append((who, "GET", f"/api/v1/users/self/courses?{q}&enrollment_type=student&enrollment_state=active"))
        out.append((who, "GET", f"/api/v1/courses?{q}"))
    for who in ("t", "admin"):
        out.append((who, "GET", f"/api/v1/courses/{s['c']}/enrollments?as_user_id={s['fake']}"))
        out.append((who, "GET", f"/api/v1/courses/{s['c']}/enrollments?as_user_id={s['fake']}&type[]=StudentEnrollment"))
    for tz in ("America/Juneau", "Europe/Zurich", "America/Argentina/Buenos_Aires", "Alaska", "Booger", "America/Nowhere", "Etc/GMT+5", "posix/America/Denver"):
        out.append(("admin", "PUT", f"/api/v1/accounts/{s['root']}", None, {"account": {"default_time_zone": tz}}))
    out.append(("admin", "PUT", f"/api/v1/accounts/{s['root']}", None, {"account": {"default_time_zone": "Etc/UTC"}}))
    return out
