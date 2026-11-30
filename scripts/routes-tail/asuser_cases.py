def cases(s):
    sis = s["sis"]
    refs = [f"sis_user_id:{sis}", f"hex:sis_user_id:{sis.encode().hex()}", f"sis_integration_id:{s['int']}",
            f"sis_login_id:{s['login'].upper()}", f"uuid:{s['uuid']}", f"lti_context_id:{s['lti']}", f"lti_1_1_id:{s['lti']}",
            "sis_user_id:bogus", f"sis_user_id:{s['dsis']}", f"sis_user_id:{s['osis']}", f"uuid:{s['o_uuid']}",
            "sis_course_id:x", "sis_user_id:", "hex:sis_user_id:zz", "abc", "self", str(s["s_id"]), "999999999",
            f"%20sis_user_id:{sis}"]
    out = []
    for who in ("admin", "t"):
        for r in refs:
            out.append((who, "GET", f"/api/v1/users/self/profile?as_user_id={r}"))
    for who in ("sa", "admin", "t"):
        out.append((who, "GET", f"/api/v1/users/self/profile?as_user_id={s['merged']}"))
    for who in ("admin", "t"):
        for r in (f"sis_user_id:{sis}", f"sis_user_id:{s['osis']}", "sis_user_id:bogus", "self", f"hex:sis_user_id:{sis.encode().hex()}"):
            out.append((who, "GET", f"/api/v1/users/{r}/page_views"))
    out.append((None, "GET", f"/api/v1/users/self/profile?as_user_id=sis_user_id:{sis}"))
    return out
