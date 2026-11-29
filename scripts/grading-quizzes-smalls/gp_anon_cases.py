def cases(s):
    out = []
    for c, gp in (("priv", "priv_gp"), ("pub", "pub_gp")):
        for who in (None, "t"):
            out.append((who, "GET", f"/api/v1/courses/{s[c]}/grading_periods"))
            out.append((who, "GET", f"/api/v1/courses/{s[c]}/grading_periods/{s[gp]}"))
        out.append((None, "GET", f"/courses/{s[c]}/grading_periods", "application/json"))
    out.append((None, "GET", "/api/v1/courses/99999999/grading_periods"))
    return out
